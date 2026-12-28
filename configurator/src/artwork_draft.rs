//! Bounded importer numbers. Invalid text never silently reuses older options.
use dashboard_startup_tools::{ConvertError, Converted, Options};

/// Seven-element JSON sequence transferred separately from the artwork buffer.
/// Preserves the existing field order and integer widths. Decoding the summary
/// alone does not validate the asset, its geometry or outstanding request.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::artwork_draft::WorkerSummary;
///
/// let summary: WorkerSummary = serde_json::from_str("[320,240,2,200,1,true,180]")?;
/// let converted = summary.with_asset(vec![1, 2]);
/// assert_eq!(converted.trim_end_ms, 180);
/// assert_eq!(converted.zero_delay_frames, 1);
/// assert_eq!(
///     serde_json::to_string(&WorkerSummary::from(&converted))?,
///     "[320,240,2,200,1,true,180]"
/// );
/// assert!(serde_json::from_str::<WorkerSummary>("[320,240,2]").is_err());
/// # Ok::<(), serde_json::Error>(())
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
    /// let summary: WorkerSummary = serde_json::from_str("[1,1,1,100,0,false,100]")?;
    /// let result = summary.with_asset(vec![1, 2, 3]);
    /// assert_eq!(result.asset, [1, 2, 3]);
    /// assert_eq!(result.source_duration_ms, 100);
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    #[inline]
    #[must_use = "validate the transferred asset before admitting the worker result"]
    pub fn with_asset(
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
/// Numeric importer control; discriminants index the six retained raw strings.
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
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fps => "Output fps (1–20)",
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
pub struct Numbers(
    /// Strings indexed by [`Number`]; malformed text remains visible.
    [String; 6],
);

impl std::fmt::Debug for Numbers {
    /// Write field byte counts without the editable strings to `formatter`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `formatter`.
    #[inline]
    fn fmt(
        &self,
        formatter: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        formatter
            .debug_struct("Numbers")
            .field("field_bytes", &self.0.each_ref().map(String::len))
            .finish_non_exhaustive()
    }
}
impl Numbers {
    /// Returns editable decimal strings from `options`; absent sheet settings use 1×1/100 ms.
    pub fn new(options: &Options) -> Self {
        Self([
            options.sample_fps.to_string(),
            options.trim_start_ms.to_string(),
            options.trim_end_ms.to_string(),
            options.sheet.map_or(1, |s| s.columns).to_string(),
            options.sheet.map_or(1, |s| s.rows).to_string(),
            options.sheet.map_or(100, |s| s.frame_ms).to_string(),
        ])
    }

    /// Returns the exact retained string for `field`, including invalid input.
    pub fn text(
        &self,
        field: Number,
    ) -> &str {
        &self.0[field as usize]
    }

    /// Replace `field` with `text`; inputs over 32 UTF-8 bytes become an invalid sentinel.
    /// No parsing or accepted-option mutation occurs.
    pub fn set(
        &mut self,
        field: Number,
        text: &str,
    ) {
        self.0[field as usize] = if text.len() > 32 {
            "[input exceeds limit]".into()
        } else {
            text.into()
        };
    }

    /// Clone `base`, parse active numeric fields, and return fully validated options.
    /// Sheet fields are ignored when `base.sheet` is absent. Whitespace is trimmed;
    /// parse/narrowing failures return `ConvertError::Options`, and validation errors
    /// propagate without modifying `base` or these raw strings.
    pub fn options(
        &self,
        base: &Options,
    ) -> Result<Options, ConvertError> {
        let mut next = base.clone();
        let parse = |field| {
            self.text(field)
                .trim()
                .parse::<u32>()
                .map_err(|_| ConvertError::Options)
        };
        next.sample_fps = parse(Number::Fps)?.try_into().map_err(|_| ConvertError::Options)?;
        next.trim_start_ms = parse(Number::Start)?;
        next.trim_end_ms = parse(Number::End)?;
        if let Some(sheet) = &mut next.sheet {
            sheet.columns = parse(Number::Columns)?.try_into().map_err(|_| ConvertError::Options)?;
            sheet.rows = parse(Number::Rows)?.try_into().map_err(|_| ConvertError::Options)?;
            sheet.frame_ms = parse(Number::Frame)?.try_into().map_err(|_| ConvertError::Options)?;
        }
        next.validate()?;
        Ok(next)
    }
}

/// Operation feedback belongs to one accepted project, including its Editor owner.
#[derive(Clone)]
pub struct ProjectFeedback {
    /// Accepted configuration identity, including the owning editor instance.
    owner: crate::editor::AcceptedConfigKey,
    /// Complete accepted-project revision, including startup/artwork changes.
    revision: crate::editor::Revision,
    /// Feedback retained for this exact project snapshot.
    text: String,
}

impl std::fmt::Debug for ProjectFeedback {
    /// Write bounded state metadata for `ProjectFeedback` to `formatter`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `formatter`.
    #[inline]
    fn fmt(
        &self,
        formatter: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        formatter
            .debug_struct("ProjectFeedback")
            .field("revision", &self.revision)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}
impl ProjectFeedback {
    /// Returns owned feedback `text` bound to `editor`'s accepted identity/revision.
    pub fn new(
        editor: &crate::editor::Editor,
        text: String,
    ) -> Self {
        Self {
            owner: editor.accepted_config_key(),
            revision: editor.accepted_revision(),
            text,
        }
    }

    /// Return stored feedback only while `editor` matches both identities; otherwise `""`.
    pub fn text<'a>(
        &'a self,
        editor: &crate::editor::Editor,
    ) -> &'a str {
        if self.owner == editor.accepted_config_key() && self.revision == editor.accepted_revision() {
            &self.text
        } else {
            ""
        }
    }
}
