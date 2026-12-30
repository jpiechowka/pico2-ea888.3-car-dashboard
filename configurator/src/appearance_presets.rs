//! Positive appearance allowlist and bounded browser presets. No firmware schema.
#![cfg_attr(doc, doc = include_str!("playback/examples/appearance-snapshot.md"))]
use core::fmt;
use core::ops::Range;
use core::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::config::{
    Color,
    ColorRole,
    DisplayToggle,
    ErrorCode,
    Field,
    GaugeKind,
    ValidationError,
    WarningColors,
    Widget,
    WidgetColors,
};
use crate::editor::{Editor, EditorError, EditorStamp, InspectionTarget, StorageFailure};
use crate::field_registry::{FieldKey, Registry};

/// Maximum named presets in one browser collection.
pub const MAX_PRESETS: usize = 16;
/// Maximum UTF-8 bytes accepted or emitted for the complete versioned preset file.
pub const MAX_PRESET_BYTES: usize = 32 * 1024;
/// Versioned localStorage key; independent of project persistence.
pub const PRESET_STORAGE_KEY: &str = "ea888-view-studio-appearance-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Portable appearance allowlist; excludes placement, units, thresholds, sources and acquisition settings.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-snapshot.md"))]
pub struct AppearanceSnapshot {
    /// RGB565 role palette, subject to shared contrast validation.
    pub colors: WidgetColors,
    /// Gauge presentation style; may change destination capability availability.
    pub gauge_style: GaugeKind,
    /// Decimal precision, admitted only in `0..=3`.
    pub decimals: u8,
    /// Desired graph visibility, copied only where destination supports it.
    pub graph: bool,
    /// Desired average visibility, copied only where destination supports it.
    pub average: bool,
    /// Desired minimum/maximum visibility, copied only where destination supports it.
    pub extrema: bool,
    /// Desired trend visibility, copied only where destination supports it.
    pub trend: DisplayToggle,
}
impl AppearanceSnapshot {
    /// Returns the appearance allowlist from `widget` without validating or capturing destination authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-snapshot.md"))]
    #[must_use = "Retain only portable visual choices."]
    #[inline]
    pub const fn from_widget(widget: &Widget) -> Self {
        Self {
            colors: widget.colors,
            gauge_style: widget.gauge.kind,
            decimals: widget.display.decimals,
            graph: widget.display.graph,
            average: widget.display.average,
            extrema: widget.display.extrema,
            trend: widget.display.trend,
        }
    }

    /// Returns success for shared-valid contrast and precision through three decimals; otherwise the precise field
    /// error. Destination compatibility still requires editor validation after applying the snapshot.
    ///
    /// # Errors
    /// Rejects excessive precision and unreadable color combinations.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-snapshot.md"))]
    #[inline]
    pub fn validate(self) -> Result<(), EditorError> { self.check().map_err(EditorError::from) }

    /// Return success for valid portable fields before binding them to a widget.
    ///
    /// Invalid precision is rejected before editing. See
    /// [`invalid_typed_snapshot_and_empty_view_have_no_editor_effects`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    ///
    /// # Errors
    ///
    /// Preserve the first invalid contrast role or an out-of-range precision.
    fn check(self) -> Result<(), SnapshotIssue> {
        if let Some(role) = self.colors.invalid_role() {
            return Err(SnapshotIssue::Contrast(role));
        }
        if self.decimals > 3 {
            return Err(SnapshotIssue::Precision);
        }
        Ok(())
    }
}

/// Portable snapshot validation has no destination index or editor state.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::appearance_presets::SnapshotIssue;
/// use dashboard_configurator::editor::EditorError;
/// use dashboard_config::Field;
///
/// let error = EditorError::from(SnapshotIssue::Precision);
/// assert!(matches!(error, EditorError::Validation(issue) if issue.field == Field::Decimals),"precision field");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotIssue {
    /// Insufficient palette contrast for the indicated role.
    Contrast(
        /// Role selected by the shared contrast validator.
        ColorRole,
    ),
    /// Fractional digits exceed the three-digit limit.
    Precision,
}

impl From<SnapshotIssue> for EditorError {
    /// Return the corresponding field-level diagnostic for `issue`.
    ///
    /// An excessive precision maps to the shared decimals field. See
    /// [`preset_diagnostics_keep_names_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn from(issue: SnapshotIssue) -> Self {
        let (code, field) = match issue {
            SnapshotIssue::Contrast(role) => (ErrorCode::Contrast, Field::Color(role)),
            SnapshotIssue::Precision => (ErrorCode::Bounds, Field::Decimals),
        };
        Self::Validation(ValidationError {
            code,
            field,
            view: None,
            widget: None,
            channel: None,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Destination set captured by a checked editor appearance request.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-target.md"))]
pub enum AppearanceScope {
    /// Only the currently selected widget.
    Selected,
    /// Every widget belonging to the selected view.
    ThisView,
    /// Every widget across all views.
    AllWidgets,
}
impl AppearanceScope {
    /// Stable UI order: selected widget, selected view, entire dashboard.
    pub const ALL: [Self; 3] = [Self::Selected, Self::ThisView, Self::AllWidgets];

    /// Returns the scope's user-facing destination label.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-target.md"))]
    #[must_use = "Display the selected appearance option."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Selected => "Selected widget",
            Self::ThisView => "This view",
            Self::AllWidgets => "All widgets",
        }
    }

    /// Returns the stable DOM ID of this scope's preview-opening control for focus restoration.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-target.md"))]
    #[must_use = "Return focus to the matching control."]
    #[inline]
    pub const fn preview_control_id(self) -> &'static str {
        match self {
            Self::Selected => "studio-appearance-open-selected",
            Self::ThisView => "studio-appearance-open-view",
            Self::AllWidgets => "studio-appearance-open-all",
        }
    }
}
/// Minted by Editor from clean accepted destinations; callers cannot retarget it.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-preview.md"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppearanceRequest {
    /// Accepted editor instance/action identity at capture.
    stamp: EditorStamp,
    /// Indexed destination authority bound to the candidate epoch.
    target: InspectionTarget,
    /// Destination expansion selected at capture.
    scope: AppearanceScope,
    /// Validated portable values; does not confer authority to a different target.
    snapshot: AppearanceSnapshot,
}
impl AppearanceRequest {
    /// Returns an editor-issued request for validated `snapshot` at the accepted revision `stamp`.
    ///
    /// The editor resolves `target` before construction and applies `scope` relative to it.
    ///
    /// A request captured before import cannot edit the imported document. See
    /// [`stale_owner_pending_json_raw_pointer_and_import_cannot_apply_or_copy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    pub(crate) const fn new(
        stamp: EditorStamp,
        target: InspectionTarget,
        scope: AppearanceScope,
        snapshot: AppearanceSnapshot,
    ) -> Self {
        Self {
            stamp,
            target,
            scope,
            snapshot,
        }
    }

    /// Returns the action stamp to check before accepting this request.
    ///
    /// An old action stamp prevents applying the request. See
    /// [`stale_owner_pending_json_raw_pointer_and_import_cannot_apply_or_copy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    pub(crate) const fn stamp(self) -> EditorStamp { self.stamp }

    /// Returns the original inspection target for resolution against the current editor.
    ///
    /// A retired inspection target cannot be reused. See
    /// [`parsed_valid_and_invalid_json_and_retired_inspection_epochs_reject_appearance`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    pub(crate) const fn target(self) -> InspectionTarget { self.target }

    /// Returns captured portable values; editor identity is retained in the request.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-preview.md"))]
    #[must_use = "Inspect the captured portable values before applying."]
    #[inline]
    pub const fn snapshot(self) -> AppearanceSnapshot { self.snapshot }

    /// Returns the captured destination scope.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-preview.md"))]
    #[must_use = "Check which widgets the request targets."]
    #[inline]
    pub const fn scope(self) -> AppearanceScope { self.scope }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Read-only application summary; never a configuration proof or publication identity.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-preview.md"))]
pub struct AppearancePreview {
    /// Number of visited destination widgets, including unchanged widgets.
    pub target_count: usize,
    /// Total unsupported target/field pairs whose old preference was retained.
    pub omitted_fields: usize,
    /// Graph, average, extrema, trend: exact unsupported target-field counts.
    pub omissions: [usize; 4],
    /// Whether at least one destination appearance differs after allowed copies.
    pub changed: bool,
    /// First full candidate validation error, or `None`; absence does not mint acceptance authority.
    pub error: Option<EditorError>,
}
/// Shared by preview and apply. Capability truth is the registry's actual
/// predicate on the resulting style/span; unsupported preferences are retained.
///
/// Applies `snapshot` to candidate `widget`, accumulating counts/change flags in `preview`.
/// Caller validates the snapshot and complete configuration; no failure is returned by this field copier.
///
/// Unsupported destination preferences survive the copy. See
/// [`capabilities_use_the_resulting_style_and_preserve_unsupported_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
pub(crate) fn apply_snapshot(
    widget: &mut Widget,
    snapshot: AppearanceSnapshot,
    preview: &mut AppearancePreview,
) {
    let before = AppearanceSnapshot::from_widget(widget);
    widget.colors = snapshot.colors;
    widget.gauge.kind = snapshot.gauge_style;
    widget.display.decimals = snapshot.decimals;
    let fields = [FieldKey::Graph, FieldKey::Average, FieldKey::Extrema, FieldKey::Trend];
    let values = [
        snapshot.graph,
        snapshot.average,
        snapshot.extrema,
        snapshot.trend.enabled(),
    ];
    for (i, ((key, value), omitted)) in fields.into_iter().zip(values).zip(&mut preview.omissions).enumerate() {
        if Registry::widget_capability(key, widget).reason().is_none() {
            match i {
                0 => widget.display.graph = value,
                1 => widget.display.average = value,
                2 => widget.display.extrema = value,
                _ => widget.display.trend = value.into(),
            }
        } else {
            *omitted = omitted.strict_add(1);
            preview.omitted_fields = preview.omitted_fields.strict_add(1);
        }
    }
    preview.target_count = preview.target_count.strict_add(1);
    preview.changed |= before != AppearanceSnapshot::from_widget(widget);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Built-in RGB565 palette overrides for the selected appearance source.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-palette.md"))]
pub enum ColorPalette {
    /// Shared default widget palette.
    Default,
    /// White content on black with grayscale tracks/borders.
    Monochrome,
    /// Red graph/gauge/peak accents and shared default warning colors.
    RedAccent,
}
impl ColorPalette {
    /// Stable palette-selector ordering.
    pub const ALL: [Self; 3] = [Self::Default, Self::Monochrome, Self::RedAccent];

    /// Returns the palette's user-facing name.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-palette.md"))]
    #[must_use = "Display the selected appearance option."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Monochrome => "High-contrast monochrome",
            Self::RedAccent => "Red accent",
        }
    }

    /// Returns a complete role palette; this does not alter existing widget state.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-palette.md"))]
    #[must_use = "Apply the resolved palette to the preview."]
    #[inline]
    pub fn colors(self) -> WidgetColors {
        if self == Self::Default {
            return WidgetColors::default();
        }
        let white = Color(0xFFFF);
        let red = Color::rgb(255, 48, 72);
        let mut colors = WidgetColors {
            background: Color(0),
            border: Color(0x4208),
            label: white,
            value: white,
            secondary: white,
            graph: white,
            gauge: white,
            track: Color(0x4208),
            ticks: white,
            average: white,
            minimum: white,
            maximum: white,
            trend: white,
            peak: white,
            warning: WarningColors {
                foreground: Color(0),
                background: white,
            },
        };
        if self == Self::RedAccent {
            colors.graph = red;
            colors.gauge = red;
            colors.peak = red;
            colors.track = Color::rgb(44, 48, 56);
            colors.ticks = Color::rgb(156, 168, 184);
            colors.warning = WarningColors::default();
        }
        colors
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Portable value source used when producing a new appearance offer.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
pub enum AppearanceSource {
    /// Read current selected widget when the offer is created.
    Selected,
    /// Use the session clipboard, if a snapshot has been copied.
    Copied,
    /// Use explicitly selected stored values.
    Preset(
        /// Portable preset values, independent of the collection's later mutations.
        AppearanceSnapshot,
    ),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Immutable UI offer combining portable values with optional checked destination requests.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-offer.md"))]
pub struct AppearanceOffer {
    /// Appearance-session choice generation, independent of editor revision.
    revision: u64,
    /// Effective source after palette override, or `None` when unavailable.
    snapshot: Option<AppearanceSnapshot>,
    /// Selected-widget copy authority, without the optional palette override.
    copy: Option<AppearanceRequest>,
    /// Selected/view/all requests; blocked destinations retain `None` independently.
    requests: [Option<AppearanceRequest>; 3],
}
impl AppearanceOffer {
    /// Returns effective portable values, or `None` for an unavailable source.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-offer.md"))]
    #[must_use = "Inspect the captured portable values before applying."]
    #[inline]
    pub const fn snapshot(self) -> Option<AppearanceSnapshot> { self.snapshot }

    /// Returns captured selected-widget copy authority, or `None` when editor admission failed.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-offer.md"))]
    #[must_use = "Check whether the selected widget can be copied."]
    #[inline]
    pub const fn copy_request(self) -> Option<AppearanceRequest> { self.copy }

    /// Returns captured authority for `scope`, or `None` when that destination could not be admitted.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-offer.md"))]
    #[must_use = "Check the preview authority before applying."]
    #[inline]
    pub const fn request(
        self,
        scope: AppearanceScope,
    ) -> Option<AppearanceRequest> {
        match scope {
            AppearanceScope::Selected => self.requests[0],
            AppearanceScope::ThisView => self.requests[1],
            AppearanceScope::AllWidgets => self.requests[2],
        }
    }
}
/// Persistent Studio state.
///
/// Choices invalidate old UI events and confirmation;
/// clipboard values remain portable while destination authority is captured in
/// the offer and validated at activation without minting replacement authority.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
#[derive(Debug)]
pub struct AppearanceSession {
    /// Source selected for subsequently produced offers.
    source: AppearanceSource,
    /// Optional complete palette override, leaving other snapshot values unchanged.
    palette: Option<ColorPalette>,
    /// Last explicitly copied portable values; not an editor capability.
    copied: Option<AppearanceSnapshot>,
    /// Currently staged preview request, cleared by choice/copy/cancel/close retirement.
    request: Option<AppearanceRequest>,
    /// Retirable generations. The current start remains valid at exhaustion.
    revisions: Range<u64>,
}
impl Default for AppearanceSession {
    /// Returns an empty session sourcing the selected widget with no palette override or preview.
    ///
    /// A fresh offer starts with the selected widget and no override. See
    /// [`preset_diagnostics_keep_names_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self {
        Self {
            source: AppearanceSource::Selected,
            palette: None,
            copied: None,
            request: None,
            revisions: 0..u64::MAX,
        }
    }
}
impl AppearanceSession {
    /// Returns the source currently selected for new offers.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
    #[must_use = "Show the selected appearance source."]
    #[inline]
    pub const fn source(&self) -> AppearanceSource { self.source }

    /// Returns the selected palette override, or `None` to retain source colors.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
    #[must_use = "Check whether a palette overrides the source."]
    #[inline]
    pub const fn palette(&self) -> Option<ColorPalette> { self.palette }

    /// Returns the staged preview request, or `None`; callers must still recheck editor authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-stage.md"))]
    #[must_use = "Check the preview authority before applying."]
    #[inline]
    pub const fn request(&self) -> Option<AppearanceRequest> { self.request }

    /// Returns whether `offer` matches this session's choice generation; does not validate editor state.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
    #[must_use = "Reject stale appearance offers."]
    #[inline]
    pub const fn is_current(
        &self,
        offer: AppearanceOffer,
    ) -> bool {
        self.revisions.start == offer.revision
    }

    /// Returns source values and captured destination requests using `editor` at `stamp`.
    /// Individual stale/blocked/invalid captures become `None`; no replacement authority is minted on activation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-offer.md"))]
    #[must_use = "Use only the captured destination requests."]
    #[inline]
    pub fn offer(
        &self,
        editor: &Editor,
        stamp: EditorStamp,
    ) -> AppearanceOffer {
        let selected = editor.selected_appearance(stamp).ok();
        let mut snapshot = match self.source {
            AppearanceSource::Selected => selected,
            AppearanceSource::Copied => self.copied,
            AppearanceSource::Preset(snapshot) => Some(snapshot),
        };
        if let Some(portable) = snapshot.as_mut()
            && let Some(palette) = self.palette
        {
            portable.colors = palette.colors();
        }
        AppearanceOffer {
            revision: self.revisions.start,
            snapshot,
            copy: selected.and_then(|source| editor.appearance_request(AppearanceScope::Selected, source, stamp).ok()),
            requests: AppearanceScope::ALL.map(|scope| editor.appearance_request(scope, snapshot?, stamp).ok()),
        }
    }

    /// Advances choice identity and clears preview; returns exhaustion without mutation instead of wrapping.
    ///
    /// Replacing a source retires its confirmation. See
    /// [`explicit_source_choices_retire_old_offers_and_confirmations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    ///
    /// # Errors
    /// Returns an exhaustion error if no new choice generation remains.
    fn retire(&mut self) -> Result<(), PresetError> {
        if self.revisions.next().is_none() {
            return Err(PresetError::Exhausted);
        }
        self.request = None;
        Ok(())
    }

    /// Selects `source` and optional `palette`, retiring old offers/preview; returns exhaustion without changing
    /// choices.
    ///
    /// # Errors
    /// Rejects generation exhaustion before replacing either choice.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
    #[inline]
    pub fn choose(
        &mut self,
        source: AppearanceSource,
        palette: Option<ColorPalette>,
    ) -> Result<(), PresetError> {
        self.retire()?;
        self.source = source;
        self.palette = palette;
        Ok(())
    }

    /// Validates and stores portable `snapshot`, retiring old offers/preview without changing source choice.
    /// Returns validation/exhaustion errors without changing the clipboard.
    ///
    /// # Errors
    /// Rejects invalid appearance values or generation exhaustion before changing the clipboard.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-copy.md"))]
    #[inline]
    pub fn copy(
        &mut self,
        snapshot: AppearanceSnapshot,
    ) -> Result<(), PresetError> {
        snapshot.check().map_err(PresetError::Snapshot)?;
        self.retire()?;
        self.copied = Some(snapshot);
        Ok(())
    }

    /// Stages captured `request` only if current `offer` contains that exact scope request.
    /// Returns stale error without replacing preview; editor admission is rechecked separately by the caller.
    ///
    /// # Errors
    /// Rejects a stale offer or a request absent from this offer.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-stage.md"))]
    #[inline]
    pub fn stage(
        &mut self,
        request: AppearanceRequest,
        offer: AppearanceOffer,
    ) -> Result<(), PresetError> {
        if !self.is_current(offer) || offer.request(request.scope()) != Some(request) {
            return Err(PresetError::Stale);
        }
        self.request = Some(request);
        Ok(())
    }

    /// Retires all offers and staged preview; returns exhaustion without changing session state.
    ///
    /// # Errors
    /// Rejects generation exhaustion without discarding the active preview.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-choice.md"))]
    #[inline]
    pub fn cancel(&mut self) -> Result<(), PresetError> { self.retire() }

    /// Closes current `request` under current `offer` and returns its scope for focus restoration.
    /// Stale/exhaustion errors preserve session state.
    ///
    /// # Errors
    /// Rejects an obsolete offer, a different preview or generation exhaustion.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-stage.md"))]
    #[inline]
    pub fn close_preview(
        &mut self,
        request: AppearanceRequest,
        offer: AppearanceOffer,
    ) -> Result<AppearanceScope, PresetError> {
        if !self.is_current(offer) || self.request != Some(request) {
            return Err(PresetError::Stale);
        }
        self.retire()?;
        Ok(request.scope())
    }

    /// Returns whether `offer` is still current and no preview has replaced the closed one.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-stage.md"))]
    #[must_use = "Do not move focus after another preview opens."]
    #[inline]
    pub const fn can_return_focus(
        &self,
        offer: AppearanceOffer,
    ) -> bool {
        self.is_current(offer) && self.request.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Named portable appearance values; schema rejects unknown fields.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
pub struct PresetRecord {
    /// Exact case-sensitive name: 1–32 printable ASCII bytes, not entirely spaces.
    name: heapless::String<32>,
    /// Contrast/precision-validated values when admitted through the store.
    snapshot: AppearanceSnapshot,
}
impl PresetRecord {
    /// Returns the portable appearance stored under this name, without granting edit authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[must_use = "Inspect or apply this preset."]
    #[inline]
    pub const fn snapshot(&self) -> AppearanceSnapshot { self.snapshot }

    /// Returns the exact stored name without trimming or normalization.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[must_use = "Use the case-sensitive preset name."]
    #[inline]
    pub fn name(&self) -> &str { &self.name }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Versioned, bounded JSON envelope separate from dashboard/project formats.
struct PresetFile {
    /// Only version 1 is admitted.
    version: u16,
    /// At most 16 records, requiring unique exact names on admission.
    records: heapless::Vec<PresetRecord, MAX_PRESETS>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Preset admission, persistence or stale-authority failure.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
pub enum PresetError {
    /// Serialized/input collection exceeds 32 KiB.
    TooLarge,
    /// JSON/schema or serialization failed.
    InvalidData,
    /// Envelope version is unsupported.
    Version,
    /// Name violates bounded printable-ASCII/nonblank rules.
    Name,
    /// Exact name already exists; replacement must be explicit.
    DuplicateName,
    /// All 16 named slots are occupied.
    Capacity,
    /// Portable colors or precision failed validation.
    Snapshot(
        /// Underlying portable field diagnostic.
        SnapshotIssue,
    ),
    /// Browser storage operation failed.
    Storage(
        /// Classified unavailable/quota failure.
        StorageFailure,
    ),
    /// Persisted observation differs or is unavailable; explicit replacement/reload is required.
    Conflict,
    /// Captured owner/version/request or offer no longer matches.
    Stale,
    /// Owner, content revision, request or session generation cannot advance without wrapping.
    Exhausted,
    /// Requested record index is absent.
    Index,
}
impl PresetError {
    /// Returns actionable bounded UI text without exposing stored content.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
    #[must_use = "Display the failure without exposing saved data."]
    #[inline]
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooLarge => "Preset records are limited to 32 KiB",
            Self::InvalidData => "Preset data is invalid; previous presets retained",
            Self::Version => "Preset version is unavailable",
            Self::Name => "Names need 1\u{2013}32 printable ASCII bytes and a non-space character",
            Self::DuplicateName => "That exact preset name already exists; use explicit Replace",
            Self::Capacity => "At most 16 named presets can be stored",
            Self::Snapshot(_) => "Preset colors or precision are invalid",
            Self::Storage(StorageFailure::Quota) => {
                "Preset storage is full; memory presets remain usable. Export a backup"
            }
            Self::Storage(_) => "Preset storage is unavailable; memory presets remain usable. Export a backup",
            Self::Conflict => "Stored presets changed; export, reload or explicitly replace them",
            Self::Stale => "Presets changed; refresh this action",
            Self::Exhausted => "Preset identity exhausted; export and reopen Studio",
            Self::Index => "This preset is unavailable",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Persistence status of the preset collection, independent of project save status.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
pub enum PresetStatus {
    /// No stored collection was observed.
    Empty,
    /// Current in-memory collection matches an acknowledged storage observation.
    Saved,
    /// In-memory collection changed since its storage observation.
    Dirty,
    /// A write capability is outstanding.
    Saving,
    /// External storage changed; in-memory records remain usable.
    Conflict,
    /// Storage read/write failed; in-memory records remain usable.
    Failed(
        /// Classified browser failure.
        StorageFailure,
    ),
    /// Stored data or identity cannot be admitted.
    Unavailable(
        /// Admission/exhaustion diagnostic.
        PresetError,
    ),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Owner and checked collection revision captured by record actions.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
pub struct PresetVersion {
    /// Globally issued owner; zero is the permanently exhausted sentinel.
    owner: usize,
    /// Advances on admitted in-memory collection publication, never wraps.
    revision: u64,
}
#[derive(Debug)]
/// Frozen compare-before-write request; browser adapter serializes access with Web Locks.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
pub struct PresetSaveRequest {
    /// Exact collection owner/content revision at preparation.
    version: PresetVersion,
    /// Checked issuance number identifying the sole active write.
    request: u64,
    /// Versioned bounded JSON to persist after authority and observation recheck.
    bytes: String,
    /// Exact prior storage contents, or `None` for expected absence.
    observed: Option<String>,
}
impl PresetSaveRequest {
    /// Returns exact prepared JSON; this borrow does not authorize an unchecked write.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
    #[must_use = "Write the frozen bytes only after checking the current request."]
    #[inline]
    pub fn json(&self) -> &str { &self.bytes }
}
/// Monotonic process-local owner issuer; exhaustion produces unavailable stores rather than reusing IDs.
static NEXT_PRESET_OWNER: AtomicUsize = AtomicUsize::new(1);
/// Separate browser persistence owner; no Editor identity or save status here.
#[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
pub struct PresetStore {
    /// Current admitted in-memory collection; preserved on failed import/reload/write.
    records: heapless::Vec<PresetRecord, MAX_PRESETS>,
    /// Owner and current content revision.
    version: PresetVersion,
    /// Last issued asynchronous write ID.
    request: u64,
    /// Only request currently allowed to finish a write, or `None`.
    active: Option<u64>,
    /// Last trusted storage text, or absence; meaningful only when observation is available.
    observed: Option<String>,
    /// Prevents ordinary save after unavailable/invalid/oversized observation.
    unavailable_observation: bool,
    /// External change latch, cleared only by admitted reload or successful explicit write.
    conflict: bool,
    /// Display status, distinct from whether an old request is still active.
    status: PresetStatus,
}

impl fmt::Debug for PresetStore {
    /// Write bounded state metadata for `PresetStore` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A named preset contributes to the count without printing its name. See
    /// [`preset_diagnostics_keep_names_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("PresetStore")
            .field("records_count", &self.records.len())
            .field("version", &self.version)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
/// Returns exact bounded `text` as a name; rejects nonprintable/non-ASCII, empty or all-space names.
///
/// Invalid names cannot replace the library. See
/// [`bounded_preset_import_names_capacity_duplicate_and_invalid_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
///
/// # Errors
/// Rejects empty, nonprintable, overlong and all-space names.
fn name(text: &str) -> Result<heapless::String<32>, PresetError> {
    if text.is_empty()
        || text.len() > 32
        || !text.bytes().all(|byte| (32..=126).contains(&byte))
        || text.bytes().all(|byte| byte == b' ')
    {
        return Err(PresetError::Name);
    }
    text.try_into().map_err(|_length| PresetError::Name)
}
/// Returns the complete collection from bounded `text` only after version/name/uniqueness/snapshot validation.
/// Any malformed, oversized or invalid record rejects the entire import.
///
/// A duplicate wire field cannot partially replace the library. See
/// [`exact_wire_limit_duplicate_fields_and_full_record_capacity_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
///
/// # Errors
/// Rejects oversized or malformed JSON, unknown versions and invalid or duplicate records.
fn decode(text: &str) -> Result<heapless::Vec<PresetRecord, MAX_PRESETS>, PresetError> {
    if text.len() > MAX_PRESET_BYTES {
        return Err(PresetError::TooLarge);
    }
    let file: PresetFile = serde_json::from_str(text).map_err(|_json| PresetError::InvalidData)?;
    if file.version != 1 {
        return Err(PresetError::Version);
    }
    for (i, record) in file.records.iter().enumerate() {
        let valid_name = name(&record.name)?;
        record.snapshot.check().map_err(PresetError::Snapshot)?;
        if file.records.iter().take(i).any(|other| other.name == valid_name) {
            return Err(PresetError::DuplicateName);
        }
    }
    Ok(file.records)
}
/// Returns version-1 bounded JSON for already-admitted `records`, or serialization/size error.
///
/// A full library must still fit its wire limit. See
/// [`exact_wire_limit_duplicate_fields_and_full_record_capacity_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
///
/// # Errors
/// Reports a serialization error or encoded output above 32 KiB.
fn encode(records: &heapless::Vec<PresetRecord, MAX_PRESETS>) -> Result<String, PresetError> {
    let text = serde_json::to_string(&PresetFile {
        version: 1,
        records: records.clone(),
    })
    .map_err(|_json| PresetError::InvalidData)?;
    if text.len() > MAX_PRESET_BYTES {
        return Err(PresetError::TooLarge);
    }
    Ok(text)
}
impl PresetStore {
    /// Returns a fresh owner initialized from storage `observation` (`None` means absent).
    /// Invalid/unavailable observations produce an empty usable collection with ordinary saves blocked;
    /// owner exhaustion produces owner zero and unavailable status instead of panicking.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
    #[inline]
    pub fn restore(observation: Result<Option<String>, StorageFailure>) -> Self {
        let owner = NEXT_PRESET_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |version| version.checked_add(1))
            .unwrap_or(0);
        let mut store = Self {
            records: heapless::Vec::new(),
            version: PresetVersion { owner, revision: 0 },
            request: 0,
            active: None,
            observed: None,
            unavailable_observation: false,
            conflict: false,
            status: PresetStatus::Empty,
        };
        match observation {
            Ok(Some(text)) => {
                match decode(&text) {
                    Ok(records) => {
                        store.records = records;
                        store.status = PresetStatus::Saved;
                    }
                    Err(error) => {
                        store.status = PresetStatus::Unavailable(error);
                        store.unavailable_observation = true;
                    }
                }
                if text.len() <= MAX_PRESET_BYTES {
                    store.observed = Some(text);
                }
            }
            Ok(None) => {}
            Err(failure) => {
                store.status = PresetStatus::Failed(failure);
                store.unavailable_observation = true;
            }
        }
        if owner == 0 {
            store.status = PresetStatus::Unavailable(PresetError::Exhausted);
        }
        store
    }

    /// Returns admitted in-memory records, including unsaved changes after storage failure/conflict.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[must_use = "Read the current bounded preset list."]
    #[inline]
    pub fn records(&self) -> &[PresetRecord] { &self.records }

    /// Returns owner/content identity to capture with indexed actions.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[must_use = "Capture the version for subsequent edits."]
    #[inline]
    pub const fn version(&self) -> PresetVersion { self.version }

    /// Returns collection persistence status; no browser storage read is performed.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
    #[must_use = "Display the last persistence outcome."]
    #[inline]
    pub const fn status(&self) -> PresetStatus { self.status }

    /// Return whether ordinary save lacks a trusted baseline. An in-memory edit
    /// can change the visible status without resolving this conflict.
    ///
    /// ```rust
    /// use dashboard_configurator::appearance_presets::PresetStore;
    /// let missing = PresetStore::restore(Ok(None));
    /// let corrupt = PresetStore::restore(Ok(Some("invalid".into())));
    /// assert!(!missing.requires_replacement());
    /// assert!(corrupt.requires_replacement());
    /// ```
    #[inline]
    #[must_use = "Gate ordinary saves until reload or explicit replacement restores the baseline."]
    pub const fn requires_replacement(&self) -> bool { self.conflict || self.unavailable_observation }

    /// Returns bounded versioned JSON for in-memory records, or encoding failure, even after persistence conflict.
    ///
    /// # Errors
    /// Reports serialization or size failure without changing the store.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-json.md"))]
    #[inline]
    pub fn export(&self) -> Result<String, PresetError> { encode(&self.records) }

    /// Returns record `index` only for matching `version`; exhausted owner, stale identity and missing index are
    /// errors.
    ///
    /// # Errors
    /// Rejects an exhausted owner, a stale version or an out-of-range index.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[inline]
    pub fn record(
        &self,
        version: PresetVersion,
        index: usize,
    ) -> Result<&PresetRecord, PresetError> {
        if self.version.owner == 0 {
            return Err(PresetError::Exhausted);
        }
        if version != self.version {
            return Err(PresetError::Stale);
        }
        self.records.get(index).ok_or(PresetError::Index)
    }

    /// Replaces the collection with already-admitted `records` after bounded encoding and revision preflight.
    /// Returns encoding/exhaustion errors without mutation; success retires active writes and preserves conflict
    /// status.
    ///
    /// Revision exhaustion prevents record replacement. See
    /// [`preset_revision_request_and_source_exhaustion_never_wrap_or_publish`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/appearance_presets.rs).
    ///
    /// # Errors
    /// Rejects encoding failure or identity exhaustion before committing the replacement.
    fn publish(
        &mut self,
        records: heapless::Vec<PresetRecord, MAX_PRESETS>,
    ) -> Result<(), PresetError> {
        drop(encode(&records)?);
        if self.version.owner == 0 {
            return Err(PresetError::Exhausted);
        }
        let revision = self.version.revision.checked_add(1).ok_or(PresetError::Exhausted)?;
        self.records = records;
        self.version.revision = revision;
        self.active = None;
        self.status = if self.conflict {
            PresetStatus::Conflict
        } else {
            PresetStatus::Dirty
        };
        Ok(())
    }

    /// Adds valid portable `snapshot` under exact `text` name and marks memory dirty/conflicted.
    /// Returns name, duplicate, snapshot, capacity or encoding/exhaustion error without changing records.
    ///
    /// # Errors
    /// Rejects invalid or duplicate names, invalid snapshots, capacity, encoding or identity exhaustion.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-add.md"))]
    #[inline]
    pub fn add(
        &mut self,
        text: &str,
        snapshot: AppearanceSnapshot,
    ) -> Result<(), PresetError> {
        let name = name(text)?;
        snapshot.check().map_err(PresetError::Snapshot)?;
        if self.records.iter().any(|record| record.name == name) {
            return Err(PresetError::DuplicateName);
        }
        let mut records = self.records.clone();
        records
            .push(PresetRecord { name, snapshot })
            .map_err(|_full| PresetError::Capacity)?;
        self.publish(records)
    }

    /// Replaces only record `index`'s values with valid `snapshot` under current `version`, retaining its name.
    /// Returns stale/index/validation/encoding/exhaustion errors without changing records.
    ///
    /// # Errors
    /// Rejects stale or missing records, invalid values, encoding errors or exhausted identities.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-edit.md"))]
    #[inline]
    pub fn replace(
        &mut self,
        version: PresetVersion,
        index: usize,
        snapshot: AppearanceSnapshot,
    ) -> Result<(), PresetError> {
        let record = self.record(version, index)?;
        snapshot.check().map_err(PresetError::Snapshot)?;
        let mut records = self.records.clone();
        *records.get_mut(index).ok_or(PresetError::Index)? = PresetRecord {
            name: record.name.clone(),
            snapshot,
        };
        self.publish(records)
    }

    /// Removes record `index` under current `version`; returns stale/index/encoding/exhaustion errors atomically.
    ///
    /// # Errors
    /// Rejects a stale or missing record, encoding failure or exhausted identity.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-edit.md"))]
    #[inline]
    pub fn remove(
        &mut self,
        version: PresetVersion,
        index: usize,
    ) -> Result<(), PresetError> {
        let record = self.record(version, index)?;
        let mut records = self.records.clone();
        records.retain(|candidate| candidate.name != record.name);
        self.publish(records)
    }

    /// Replaces all in-memory records with bounded versioned `text`; returns admission/exhaustion errors atomically.
    /// Import does not overwrite browser storage or clear an external conflict.
    ///
    /// # Errors
    /// Rejects invalid files and identity exhaustion without replacing the collection.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-json.md"))]
    #[inline]
    pub fn import(
        &mut self,
        text: &str,
    ) -> Result<(), PresetError> {
        self.publish(decode(text)?)
    }

    /// Compares actual storage `observation` with the trusted baseline, retaining in-memory records.
    /// Changed/unavailable observations retire writes and set conflict/failure; identical trusted observations do
    /// nothing.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-status.md"))]
    #[inline]
    pub fn observe(
        &mut self,
        observation: Result<Option<String>, StorageFailure>,
    ) {
        match observation {
            Ok(current) if !self.unavailable_observation && current == self.observed => {}
            Ok(_) => {
                self.active = None;
                self.conflict = true;
                self.status = PresetStatus::Conflict;
            }
            Err(failure) => {
                self.active = None;
                self.observed = None;
                self.unavailable_observation = true;
                self.status = PresetStatus::Failed(failure);
            }
        }
    }

    /// Explicitly replaces memory from actual storage `observation` (`None` clears the collection).
    /// Returns admission/storage/exhaustion errors while retaining records; storage/decode failures retire write
    /// authority. Success advances version, clears conflict and marks the observed collection saved/empty.
    ///
    /// # Errors
    /// Reports storage, admission and identity errors. Invalid observations retire write authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-json.md"))]
    #[inline]
    pub fn reload(
        &mut self,
        observation: Result<Option<String>, StorageFailure>,
    ) -> Result<(), PresetError> {
        let current = match observation {
            Ok(current) => current,
            Err(failure) => {
                self.observe(Err(failure));
                return Err(PresetError::Storage(failure));
            }
        };
        let records = match current.as_ref() {
            Some(text) => {
                match decode(text) {
                    Ok(records) => records,
                    Err(error) => {
                        self.failed_observation(error);
                        return Err(error);
                    }
                }
            }
            None => heapless::Vec::new(),
        };
        self.publish(records)?;
        self.observed = current;
        self.unavailable_observation = false;
        self.conflict = false;
        self.status = if self.observed.is_some() {
            PresetStatus::Saved
        } else {
            PresetStatus::Empty
        };
        Ok(())
    }

    /// Returns frozen write bytes and trusted compare baseline; conflict/unavailable observation blocks ordinary save.
    /// Encoding/exhaustion errors preserve issuance; preparation itself performs no browser I/O.
    ///
    /// # Errors
    /// Rejects unresolved storage state, serialization failure or exhausted identities.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
    #[inline]
    pub fn begin_save(&mut self) -> Result<PresetSaveRequest, PresetError> {
        if self.requires_replacement() {
            return Err(PresetError::Conflict);
        }
        self.prepare(self.observed.clone())
    }

    /// Explicit replacement captures a fresh bounded observation, still compared
    /// inside the lock; this never grants an unconditional overwrite.
    /// `current` is the actual storage text or absence. Returns a prepared request, or size/encoding/exhaustion error;
    /// oversized observation retires authority and marks storage unavailable.
    ///
    /// # Errors
    /// Rejects oversized observations, encoding failure or exhausted identities.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-replace.md"))]
    #[inline]
    pub fn begin_replace(
        &mut self,
        current: Option<&str>,
    ) -> Result<PresetSaveRequest, PresetError> {
        if current.is_some_and(|text| text.len() > MAX_PRESET_BYTES) {
            self.failed_observation(PresetError::TooLarge);
            return Err(PresetError::TooLarge);
        }
        self.prepare(current.map(str::to_owned))
    }

    /// Retires write authority and trusted baseline, recording admission `error` while retaining records.
    ///
    /// A failed reload retires the previous write authority. See
    /// [`failed_reload_observations_retire_saved_status_and_old_write_authority`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/appearance_presets.rs).
    fn failed_observation(
        &mut self,
        error: PresetError,
    ) {
        self.active = None;
        self.observed = None;
        self.unavailable_observation = true;
        self.status = PresetStatus::Unavailable(error);
    }

    /// The browser passes the actual read result to this producer; a failure
    /// retires persistence authority instead of being only a transient notice.
    /// Returns a compare-before-write request from fresh `observation`, or storage/size/encoding/exhaustion error.
    ///
    /// # Errors
    /// Reports read failure, an oversized baseline, encoding failure or exhausted identities.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-replace.md"))]
    #[inline]
    pub fn begin_replace_observation(
        &mut self,
        observation: Result<Option<String>, StorageFailure>,
    ) -> Result<PresetSaveRequest, PresetError> {
        match observation {
            Ok(current) => self.begin_replace(current.as_deref()),
            Err(failure) => {
                self.observe(Err(failure));
                Err(PresetError::Storage(failure))
            }
        }
    }

    /// Returns a new frozen write with expected `observed` storage baseline; successful issuance replaces prior writes.
    /// Encoding/owner/request exhaustion leaves state unchanged. Caller must have admitted the baseline's bound.
    ///
    /// An exhausted request issuer cannot publish a save. See
    /// [`preset_revision_request_and_source_exhaustion_never_wrap_or_publish`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/appearance_presets.rs).
    ///
    /// # Errors
    /// Reports encoding failure or an unavailable owner or request identity.
    fn prepare(
        &mut self,
        observed: Option<String>,
    ) -> Result<PresetSaveRequest, PresetError> {
        let bytes = self.export()?;
        if self.version.owner == 0 {
            return Err(PresetError::Exhausted);
        }
        let request = self.request.checked_add(1).ok_or(PresetError::Exhausted)?;
        self.request = request;
        self.active = Some(request);
        self.status = PresetStatus::Saving;
        Ok(PresetSaveRequest {
            version: self.version,
            request,
            bytes,
            observed,
        })
    }

    /// Returns whether `request` matches both collection version and the sole active issuance number.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
    #[must_use = "Reject obsolete save completions."]
    #[inline]
    pub fn save_is_current(
        &self,
        request: &PresetSaveRequest,
    ) -> bool {
        self.version == request.version && self.active == Some(request.request)
    }

    /// Returns success only for current `request` and exact `current` storage text/absence matching its baseline.
    /// Stale/conflict errors prohibit writing; caller must hold the browser lock across read, check and write.
    ///
    /// # Errors
    /// Rejects an obsolete request or a mismatched storage observation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
    #[inline]
    pub fn check_write(
        &self,
        request: &PresetSaveRequest,
        current: Option<&str>,
    ) -> Result<(), PresetError> {
        if !self.save_is_current(request) {
            return Err(PresetError::Stale);
        }
        if current != request.observed.as_deref() {
            return Err(PresetError::Conflict);
        }
        Ok(())
    }

    /// Records actual write `result` for current `request`, clearing its authority and retaining memory records.
    /// Returns stale error for obsolete completion; returns success even when a storage failure is recorded in status.
    /// Successful writes replace the trusted observation and clear conflict/unavailability.
    ///
    /// # Errors
    /// Rejects obsolete completions. Current storage failures are recorded in the store status.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-save.md"))]
    #[inline]
    pub fn finish_save(
        &mut self,
        request: &PresetSaveRequest,
        result: Result<(), StorageFailure>,
    ) -> Result<(), PresetError> {
        if !self.save_is_current(request) {
            return Err(PresetError::Stale);
        }
        self.active = None;
        match result {
            Ok(()) => {
                self.observed = Some(request.bytes.clone());
                self.unavailable_observation = false;
                self.conflict = false;
                self.status = PresetStatus::Saved;
            }
            Err(failure) => self.status = PresetStatus::Failed(failure),
        }
        Ok(())
    }

    /// A rejected Web Locks promise owns the outcome only until its write
    /// callback has resolved the same request. A later promise rejection must
    /// not report the callback's outcome a second time.
    /// Returns whether current `request` was completed as unavailable; false means another outcome already retired it.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-replace.md"))]
    #[inline]
    pub fn reject_lock(
        &mut self,
        request: &PresetSaveRequest,
    ) -> bool {
        self.finish_save(request, Err(StorageFailure::Unavailable)).is_ok()
    }

    /// Retires write authority without rewriting status or records; browser adapters own timer/promise cancellation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preset-replace.md"))]
    #[inline]
    pub const fn cancel(&mut self) { self.active = None; }
}

#[cfg(test)]
mod exhaustion_tests {
    //! Checked-owner and counter boundaries must reject operations without partial publication.
    use alloc::format;

    use super::*;
    use crate::config::default_config;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Returns a portable snapshot from the reviewed default widget.
    ///
    /// A valid captured style isolates the effect of exhausted counters. See
    /// [`preset_revision_request_and_source_exhaustion_never_wrap_or_publish`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/appearance_presets.rs).
    ///
    /// # Errors
    /// Returns a missing-fixture error if the defaults have no widgets.
    fn snapshot() -> Result<AppearanceSnapshot, String> {
        default_config()
            .widgets
            .first()
            .map(AppearanceSnapshot::from_widget)
            .checked()
    }
    /// Returns success when v1 presets preserve Boolean trend flags and reject string values.
    ///
    /// # Errors
    /// Reports missing defaults, rejected valid data or a changed JSON representation.
    #[test]
    fn trend_preserves_boolean_preset_schema() -> Result<(), String> {
        let mut style = snapshot()?;
        for enabled in [false, true] {
            style.trend = DisplayToggle::from(enabled);
            let mut value = serde_json::to_value(style).checked()?;
            let trend = value.get_mut("trend").checked()?;
            check_eq!(trend.as_bool(), Some(enabled));
            *trend = serde_json::Value::Bool(!enabled);
            let decoded = serde_json::from_value::<AppearanceSnapshot>(value.clone()).checked()?;
            check_eq!(decoded.trend.enabled(), !enabled);
            *value.get_mut("trend").checked()? = serde_json::Value::String(enabled.to_string());
            check!(serde_json::from_value::<AppearanceSnapshot>(value).is_err());
        }
        Ok(())
    }

    /// Sentinel owner zero cannot resolve records even when a caller presents the same sentinel version.
    ///
    /// # Errors
    /// Returns the failed setup or an incorrect sentinel-owner disposition.
    #[test]
    fn exhausted_unissued_owner_cannot_resolve_a_record_from_another_unissued_owner() -> Result<(), String> {
        let mut store = PresetStore::restore(Ok(None));
        store.add("Existing", snapshot()?).checked()?;
        store.version.owner = 0;
        check_eq!(store.record(store.version(), 0), Err(PresetError::Exhausted));
        Ok(())
    }
    /// Collection/request/session exhaustion cannot wrap identities or overwrite records, clipboard or source choices.
    ///
    /// # Errors
    /// Returns a setup failure or reports a wrapped identity or changed record.
    #[test]
    fn preset_revision_request_and_source_exhaustion_never_wrap_or_publish() -> Result<(), String> {
        let mut store = PresetStore::restore(Ok(None));
        store.add("Existing", snapshot()?).checked()?;
        store.version.revision = u64::MAX;
        let before = store.export().checked()?;
        check_eq!(store.add("New", snapshot()?), Err(PresetError::Exhausted));
        check_eq!(store.export().checked()?, before);
        store.request = u64::MAX;
        check!(matches!(store.begin_save(), Err(PresetError::Exhausted)));
        check_eq!(store.active, None);
        check_eq!(store.status(), PresetStatus::Dirty);
        let mut session = AppearanceSession {
            revisions: u64::MAX..u64::MAX,
            ..AppearanceSession::default()
        };
        check_eq!(
            session.choose(AppearanceSource::Copied, None),
            Err(PresetError::Exhausted)
        );
        check_eq!(session.source(), AppearanceSource::Selected);
        check_eq!(session.copy(snapshot()?), Err(PresetError::Exhausted));
        check_eq!(session.copied, None);
        Ok(())
    }
}
