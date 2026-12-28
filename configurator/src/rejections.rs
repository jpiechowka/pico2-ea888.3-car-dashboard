//! Browser-only inspection of rejected drafts, never a configuration proof.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_config::default_config;
//! use dashboard_configurator::diagnostic::{ValidationReport, collect_candidate};
//! let mut config = default_config();
//! config.views.clear();
//! let report = collect_candidate(&config);
//! assert!(
//!     ValidationReport::first_config_error(&report).is_some(),
//!     "missing views"
//! );
//! let valid = collect_candidate(&default_config());
//! assert!(
//!     ValidationReport::first_config_error(&valid).is_none(),
//!     "factory defaults"
//! );
//! ```
use core::fmt;
use core::ops::ControlFlow;

use dashboard_config::{
    AdvancedDisplay,
    Band,
    Channel,
    ColorRole,
    Config,
    ConfigError,
    Gauge,
    Geometry,
    GraphRange,
    Orientation,
    ReferenceMode,
    Secondary,
    ValidatedConfig,
    ValidationIssue,
    Widget,
    WidgetChannel,
    WidgetColors,
    default_ignition_widget,
    default_widget_for_channel,
    validate,
    visit_validation,
};

use crate::transactions::{EditorError, RawField, RawInput, WidgetField, apply_raw};

/// Shared retention cap for semantic and raw-input diagnostics; traversal still counts omitted issues.
const ISSUE_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Why a retained raw control could not be replayed into the candidate.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::diagnostic::{Draft, RawDiagnostic, RawDiagnosticCategory};
/// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let draft = Draft {
///         config: editor.preview().config().clone(),
///         raw: vec![RawInput {
///             field: RawField::ControlHoldMilliseconds,
///             text: "invalid".into(),
///         }],
///         error: EditorError::InvalidDraft,
///     };
///     let report = draft.validation_report();
///     let issue: Option<&RawDiagnostic> = report.raw_errors.first();
///     assert_eq!(
///         issue.map(|raw| raw.category),
///         Some(RawDiagnosticCategory::Parse),
///         "repair retained text"
///     );
/// }
/// ```
pub enum RawDiagnosticCategory {
    /// Text does not parse as the control's expected scalar/color/address.
    Parse,
    /// Text or bounded collection capacity was exceeded.
    Capacity,
    /// Owner/variant/index is missing, ambiguous or inapplicable.
    Unavailable,
    /// Parsed input failed immediate shared semantic validation.
    SemanticInput,
}

#[derive(Clone, Debug, PartialEq, Eq, Copy)]
/// Repair location for one failed raw replay; original text stays in the candidate owner.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::diagnostic::{Draft, RawDiagnostic, RawDiagnosticCategory};
/// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let draft = Draft {
///         config: editor.preview().config().clone(),
///         raw: vec![RawInput {
///             field: RawField::ControlHoldMilliseconds,
///             text: "invalid".into(),
///         }],
///         error: EditorError::InvalidDraft,
///     };
///     let report = draft.validation_report();
///     let issue: Option<&RawDiagnostic> = report.raw_errors.first();
///     assert_eq!(
///         issue.map(|raw| raw.category),
///         Some(RawDiagnosticCategory::Parse),
///         "repair retained text"
///     );
/// }
/// ```
pub struct RawDiagnostic {
    /// Index into the exact draft's retained raw vector, not stable across revisions.
    pub raw_index: usize,
    /// Typed control identity used to recheck an inspection capability.
    pub field: RawField,
    /// User-facing failure grouping.
    pub category: RawDiagnosticCategory,
    /// Original typed replay error.
    pub error: EditorError,
}

/// Retention is shared across categories; traversal continues after the cap.
/// No raw text is copied into the report. The candidate owns the repair input.
///
/// # Examples
///
/// ```rust
/// use dashboard_config::default_config;
/// use dashboard_configurator::diagnostic::{ValidationReport, collect_candidate};
/// let mut config = default_config();
/// config.views.clear();
/// let report = collect_candidate(&config);
/// assert!(
///     ValidationReport::first_config_error(&report).is_some(),
///     "missing views"
/// );
/// let valid = collect_candidate(&default_config());
/// assert!(
///     ValidationReport::first_config_error(&valid).is_none(),
///     "factory defaults"
/// );
/// ```
#[derive(Debug, Default)]
pub struct ValidationReport {
    /// Shared semantic issues in validator traversal order within the shared retention cap.
    pub issues: Vec<ValidationIssue>,
    /// Raw replay errors retained before semantic traversal, sharing the same cap.
    pub raw_errors: Vec<RawDiagnostic>,
    /// Further issues encountered after the combined 128-entry cap.
    pub omitted: usize,
}

impl ValidationReport {
    /// Returns whether one more raw or semantic diagnostic fits the shared cap.
    ///
    /// With 129 malformed fields, 128 are retained and semantic failures still count.
    /// See [`invalid_history_and_shared_issue_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
    const fn has_capacity(&self) -> bool { self.issues.len().saturating_add(self.raw_errors.len()) < ISSUE_LIMIT }

    /// Traverses all shared validation issues in `config`, retaining bounded entries and counting the remainder.
    /// This inspection visitor does not create a `ValidatedConfig` proof.
    ///
    /// With 129 malformed fields, 128 are retained and semantic failures still count.
    /// See [`invalid_history_and_shared_issue_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
    fn collect(
        &mut self,
        config: &Config,
    ) {
        let outcome = visit_validation(config, |issue| {
            if self.has_capacity() {
                self.issues.push(issue);
            } else {
                self.omitted = self.omitted.saturating_add(1);
            }
            ControlFlow::Continue(())
        });
        debug_assert!(outcome.is_continue(), "a complete report visits every issue");
    }

    /// Returns the first retained semantic issue as a codec error, or `None`; raw errors are not folded into it.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::diagnostic::{ValidationReport, collect_candidate};
    /// let mut config = default_config();
    /// config.views.clear();
    /// let report = collect_candidate(&config);
    /// assert!(
    ///     ValidationReport::first_config_error(&report).is_some(),
    ///     "missing views"
    /// );
    /// let valid = collect_candidate(&default_config());
    /// assert!(
    ///     ValidationReport::first_config_error(&valid).is_none(),
    ///     "factory defaults"
    /// );
    /// ```
    #[must_use = "inspect the first shared validation error"]
    #[inline]
    pub fn first_config_error(&self) -> Option<ConfigError> {
        self.issues.first().map(|issue| ConfigError::Validation(issue.error))
    }

    /// Returns an inspection label for `issue` using indexed owners in `config`, so duplicate IDs do not redirect
    /// labels. Missing indices omit owner detail; returned user labels must be rendered as text, never markup.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::diagnostic::{ValidationReport, collect_candidate};
    /// let mut config = default_config();
    /// config.views.clear();
    /// let report = collect_candidate(&config);
    /// let label = report
    ///     .issues
    ///     .first()
    ///     .map(|issue| ValidationReport::describe(&report, &config, issue));
    /// assert!(
    ///     label.is_some_and(|text| text.contains(": ")),
    ///     "location and code"
    /// );
    /// ```
    #[must_use = "present the original location"]
    #[inline]
    pub fn describe(
        &self,
        config: &Config,
        issue: &ValidationIssue,
    ) -> String {
        let label = match (
            issue
                .location
                .widget_index()
                .and_then(|index| config.widgets.get(index)),
            issue.location.view_index().and_then(|index| config.views.get(index)),
            issue.location.channel_index().and_then(|index| Channel::ALL.get(index)),
        ) {
            (Some(widget), ..) => {
                format!(
                    " (view {}, widget {}: {:?})",
                    widget.view,
                    widget.id,
                    widget.label.as_str()
                )
            }
            (None, Some(view), _) => format!(" (view {}: {:?})", view.id, view.name.as_str()),
            (None, None, Some(channel)) => format!(" ({})", channel.label()),
            (None, None, None) => String::new(),
        };
        format!("{}{label}: {:?}", issue.location, issue.error.code)
    }
}

/// Returns all retained/countable semantic issues for candidate `config`, without accepting it or copying raw text.
///
/// # Examples
///
/// ```rust
/// use dashboard_config::default_config;
/// use dashboard_configurator::diagnostic::{ValidationReport, collect_candidate};
/// let mut config = default_config();
/// config.views.clear();
/// let report = collect_candidate(&config);
/// assert!(
///     ValidationReport::first_config_error(&report).is_some(),
///     "missing views"
/// );
/// let valid = collect_candidate(&default_config());
/// assert!(
///     ValidationReport::first_config_error(&valid).is_none(),
///     "factory defaults"
/// );
/// ```
#[must_use = "review the validation findings"]
#[inline]
pub fn collect_candidate(config: &Config) -> ValidationReport {
    let mut report = ValidationReport::default();
    report.collect(config);
    report
}

/// Inspection-only rejected visual configuration and retained raw controls; never export/build authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::diagnostic::{Draft, RawDiagnostic, RawDiagnosticCategory};
/// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let draft = Draft {
///         config: editor.preview().config().clone(),
///         raw: vec![RawInput {
///             field: RawField::ControlHoldMilliseconds,
///             text: "invalid".into(),
///         }],
///         error: EditorError::InvalidDraft,
///     };
///     let report = draft.validation_report();
///     let issue: Option<&RawDiagnostic> = report.raw_errors.first();
///     assert_eq!(
///         issue.map(|raw| raw.category),
///         Some(RawDiagnosticCategory::Parse),
///         "repair retained text"
///     );
/// }
/// ```
pub struct Draft {
    /// Candidate configuration after best-effort raw replay; may remain invalid.
    pub config: Config,
    /// Original raw repair text in replay order.
    pub raw: Vec<RawInput>,
    /// Reducer's retained rejection cause, used when no finer descriptive differences are available.
    pub error: EditorError,
}

impl fmt::Debug for Draft {
    /// Write the draft error and number of raw fields without showing their values to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A rejected control delay reports one raw field without printing the input. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Draft")
            .field("raw_count", &self.raw.len())
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl Draft {
    /// Returns bounded raw/semantic diagnostics after replaying every raw field into a disposable clone.
    /// Replay continues after individual failures; successful unrelated values remain inspectable without acceptance.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic::{Draft, RawDiagnostic, RawDiagnosticCategory};
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let draft = Draft {
    ///         config: editor.preview().config().clone(),
    ///         raw: vec![RawInput {
    ///             field: RawField::ControlHoldMilliseconds,
    ///             text: "invalid".into(),
    ///         }],
    ///         error: EditorError::InvalidDraft,
    ///     };
    ///     let report = draft.validation_report();
    ///     let issue: Option<&RawDiagnostic> = report.raw_errors.first();
    ///     assert_eq!(
    ///         issue.map(|raw| raw.category),
    ///         Some(RawDiagnosticCategory::Parse),
    ///         "repair retained text"
    ///     );
    /// }
    /// ```
    #[must_use = "inspect raw and semantic failures"]
    #[inline]
    pub fn validation_report(&self) -> ValidationReport {
        let mut report = ValidationReport::default();
        let mut scratch = self.config.clone();
        for (raw_index, input) in self.raw.iter().enumerate() {
            if let Err(error) = apply_raw(&mut scratch, input) {
                let category = match error {
                    EditorError::Parse(_) => RawDiagnosticCategory::Parse,
                    EditorError::TextCapacity | EditorError::RawTooLong | EditorError::RawCapacity => {
                        RawDiagnosticCategory::Capacity
                    }
                    EditorError::Validation(_) => RawDiagnosticCategory::SemanticInput,
                    EditorError::Project(_)
                    | EditorError::Codec(_)
                    | EditorError::MissingView(_)
                    | EditorError::MissingWidget(_)
                    | EditorError::LastView
                    | EditorError::ViewCapacity
                    | EditorError::WidgetCapacity
                    | EditorError::InvalidIndex
                    | EditorError::LayoutCannotFit(_)
                    | EditorError::SelectionMismatch
                    | EditorError::NoUndo
                    | EditorError::NoRedo
                    | EditorError::CounterExhausted
                    | EditorError::InvalidDraft
                    | EditorError::JsonPending
                    | EditorError::StartupPending
                    | EditorError::JsonTooLong
                    | EditorError::PointerActive
                    | EditorError::ImportPending
                    | EditorError::AmbiguousTarget
                    | EditorError::StaleToken
                    | EditorError::FieldUnavailable
                    | EditorError::RepairFieldFirst(_)
                    | EditorError::SavedVersion
                    | EditorError::Storage(_) => RawDiagnosticCategory::Unavailable,
                };
                if report.has_capacity() {
                    report.raw_errors.push(RawDiagnostic {
                        raw_index,
                        field: input.field,
                        category,
                        error,
                    });
                } else {
                    report.omitted = report.omitted.saturating_add(1);
                }
            }
        }
        report.collect(&scratch);
        report
    }

    /// Returns retained raw label for uniquely identified `widget`, otherwise its stored label.
    /// Missing/duplicate candidate identity prevents borrowing another widget's raw text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic::Draft;
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let draft = Draft {
    ///         config: editor.preview().config().clone(),
    ///         raw: vec![RawInput {
    ///             field: RawField::ControlHoldMilliseconds,
    ///             text: "invalid".into(),
    ///         }],
    ///         error: EditorError::InvalidDraft,
    ///     };
    ///     let first = draft.config.widgets.first();
    ///     assert!(
    ///         first.is_some_and(|widget| draft.label(widget) == widget.label.as_str()),
    ///         "no raw label override"
    ///     );
    /// }
    /// ```
    #[must_use = "use the display label"]
    #[inline]
    pub fn label<'input>(
        &'input self,
        widget: &'input Widget,
    ) -> &'input str {
        if self
            .config
            .widgets
            .iter()
            .filter(|candidate| candidate.id == widget.id)
            .count()
            != 1
        {
            return &widget.label;
        }
        self.raw
            .iter()
            .find_map(|input| {
                (input.field == RawField::Widget(widget.id, WidgetField::Label)).then_some(input.text.as_str())
            })
            .unwrap_or(&widget.label)
    }

    /// Returns raw/stored name for `view`, or explicit ambiguous/unknown text; duplicate IDs never select arbitrarily.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic::Draft;
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let draft = Draft {
    ///         config: editor.preview().config().clone(),
    ///         raw: vec![RawInput {
    ///             field: RawField::ControlHoldMilliseconds,
    ///             text: "invalid".into(),
    ///         }],
    ///         error: EditorError::InvalidDraft,
    ///     };
    ///     assert_eq!(draft.name(u8::MAX), "UNKNOWN VIEW", "absent view");
    /// }
    /// ```
    #[must_use = "show the current view name"]
    #[inline]
    pub fn name(
        &self,
        view: u8,
    ) -> &str {
        if self
            .config
            .views
            .iter()
            .filter(|candidate| candidate.id == view)
            .count()
            > 1
        {
            return "AMBIGUOUS VIEW";
        }
        self.raw
            .iter()
            .find_map(|input| (input.field == RawField::ViewName(view)).then_some(input.text.as_str()))
            .or_else(|| {
                self.config
                    .views
                    .iter()
                    .find(|candidate| candidate.id == view)
                    .map(|candidate| candidate.name.as_str())
            })
            .unwrap_or("UNKNOWN VIEW")
    }

    /// Returns candidate widget IDs in `view` affected by differences from `accepted`, relevant raw inputs or
    /// collisions. Both overlap participants are included; the list is diagnostic and duplicate candidate IDs are
    /// not unique authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic::Draft;
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let draft = Draft {
    ///         config: editor.preview().config().clone(),
    ///         raw: vec![RawInput {
    ///             field: RawField::ControlHoldMilliseconds,
    ///             text: "invalid".into(),
    ///         }],
    ///         error: EditorError::InvalidDraft,
    ///     };
    ///     assert!(
    ///         draft
    ///             .affected(editor.preview(), draft.config.boot_view)
    ///             .is_empty(),
    ///         "control timing leaves placements unchanged"
    ///     );
    /// }
    /// ```
    #[must_use = "mark affected widgets"]
    #[inline]
    pub fn affected(
        &self,
        accepted: &ValidatedConfig,
        view: u8,
    ) -> Vec<u16> {
        let mut ids: Vec<_> = self
            .config
            .widgets
            .iter()
            .filter(|widget| widget.view == view)
            .filter(|widget| {
                accepted
                    .config()
                    .widgets
                    .iter()
                    .find(|original| original.id == widget.id)
                    != Some(*widget)
                    || self.config.view_orientation(widget.view) != accepted.config().view_orientation(widget.view)
                    || (widget.channel == WidgetChannel::Lambda && self.config.fuel != accepted.config().fuel)
                    || widget.channel.scalar().is_some_and(|channel| {
                        self.config.sources.get(channel.index()) != accepted.config().sources.get(channel.index())
                    })
                    || self.config.warnings != accepted.config().warnings
                    || widget.channel.scalar().is_some_and(|channel| {
                        self.config.history_seconds.get(channel.index())
                            != accepted.config().history_seconds.get(channel.index())
                    })
                    || self.config.reduced_motion != accepted.config().reduced_motion
                    || self.config.views.iter().find(|candidate| candidate.id == widget.view)
                        != accepted
                            .config()
                            .views
                            .iter()
                            .find(|candidate| candidate.id == widget.view)
                    || self.raw.iter().any(|input| {
                        match input.field {
                            RawField::Widget(id, _) => id == widget.id,
                            RawField::Fuel(_) => widget.channel == WidgetChannel::Lambda,
                            RawField::Source(channel, _) | RawField::HistorySeconds(channel) => {
                                Some(channel) == widget.channel.scalar()
                            }
                            RawField::ViewName(id) => id == widget.view,
                            RawField::WarningPageMilliseconds | RawField::WarningColor { foreground: _ } => true,

                            RawField::ControlHoldMilliseconds
                            | RawField::Led { warning: _, field: _ }
                            | RawField::Ble(_) => false,
                        }
                    })
            })
            .map(|widget| widget.id)
            .collect();
        // Mark both participants of original collision, even if only one was moved.
        for (index, original) in self
            .config
            .widgets
            .iter()
            .enumerate()
            .filter(|&(_, widget)| widget.view == view)
        {
            for other in self
                .config
                .widgets
                .iter()
                .skip(index.strict_add(1))
                .filter(|widget| widget.view == view)
            {
                if original
                    .placement
                    .occupied_in(
                        self.config
                            .view_orientation(view)
                            .unwrap_or(self.config.orientation)
                            .geometry(),
                    )
                    .zip(
                        other.placement.occupied_in(
                            self.config
                                .view_orientation(view)
                                .unwrap_or(self.config.orientation)
                                .geometry(),
                        ),
                    )
                    .is_some_and(|(first_mask, second_mask)| first_mask & second_mask != 0)
                {
                    if !ids.contains(&original.id) {
                        ids.push(original.id);
                    }
                    if !ids.contains(&other.id) {
                        ids.push(other.id);
                    }
                }
            }
        }
        ids
    }

    /// Returns human-inspectable raw/candidate differences from `accepted`, plus explicit display-fallback notes.
    /// Text may contain retained user input and is for escaped local UI only; it is not suitable for helper telemetry.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic::Draft;
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField, RawInput};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let draft = Draft {
    ///         config: editor.preview().config().clone(),
    ///         raw: vec![RawInput {
    ///             field: RawField::ControlHoldMilliseconds,
    ///             text: "invalid".into(),
    ///         }],
    ///         error: EditorError::InvalidDraft,
    ///     };
    ///     assert!(
    ///         draft
    ///             .descriptions(editor.preview())
    ///             .iter()
    ///             .any(|text| text.contains("invalid")),
    ///         "display repair text"
    ///     );
    /// }
    /// ```
    #[must_use = "display the rejected changes"]
    #[inline]
    pub fn descriptions(
        &self,
        accepted: &ValidatedConfig,
    ) -> Vec<String> {
        let mut lines: Vec<_> = self
            .raw
            .iter()
            .map(|input| format!("{:?}: {:?}", input.field, input.text))
            .collect();
        for widget in &self.config.widgets {
            let existing = accepted
                .config()
                .widgets
                .iter()
                .find(|candidate| candidate.id == widget.id);
            if existing.is_none_or(|candidate| candidate.placement != widget.placement || candidate.view != widget.view)
            {
                lines.push(format!(
                    "Widget {}: view {}, column {}, row {}, {}×{}{}",
                    widget.id,
                    widget.view,
                    u16::from(widget.placement.column).strict_add(1),
                    u16::from(widget.placement.row).strict_add(1),
                    widget.placement.span.columns(),
                    widget.placement.span.rows(),
                    if widget
                        .placement
                        .rect_in(
                            self.config
                                .view_orientation(widget.view)
                                .unwrap_or(self.config.orientation)
                                .geometry()
                        )
                        .is_none()
                    {
                        " (outside screen; diagnostic position clamped to the grid)"
                    } else {
                        ""
                    }
                ));
            }
            if let Some(previous) = existing {
                if previous.label != widget.label {
                    lines.push(format!("Widget {} label: {:?}", widget.id, widget.label));
                }
                if previous.gauge != widget.gauge {
                    lines.push(format!("Widget {} gauge: {:?}", widget.id, widget.gauge));
                }
                for role in ColorRole::ALL {
                    if role.get(&previous.colors) != role.get(&widget.colors) {
                        lines.push(format!(
                            "Widget {} {}: {}",
                            widget.id,
                            role.label(),
                            role.get(&widget.colors).hex()
                        ));
                    }
                }
                if previous.display != widget.display {
                    lines.push(format!("Widget {} display: {:?}", widget.id, widget.display));
                }
                if previous.warning != widget.warning {
                    lines.push(format!("Widget {} warning: {:?}", widget.id, widget.warning));
                }
                if previous.advanced != widget.advanced {
                    lines.push(format!("Widget {} advanced display: {:?}", widget.id, widget.advanced));
                }
            }
            lines.extend(projection_notes(widget));
        }
        self.describe_global(accepted, &mut lines);
        if lines.is_empty() {
            lines.push(format!("Rejected setting: {:?}", self.error));
        }
        lines
    }

    /// Appends changes outside individual widgets to `lines`, comparing with `accepted`.
    ///
    /// A rejected zero-second history remains visible alongside the accepted duration.
    /// See [`invalid_history_and_shared_issue_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
    fn describe_global(
        &self,
        accepted: &ValidatedConfig,
        lines: &mut Vec<String>,
    ) {
        if self.config.fuel != accepted.config().fuel {
            lines.push(format!("Fuel and AFR: {:?}", self.config.fuel));
        }
        if self.config.warning_colors != accepted.config().warning_colors {
            lines.push(format!(
                "Combined warning colours: {} on {}",
                self.config.warning_colors.foreground.hex(),
                self.config.warning_colors.background.hex()
            ));
        }
        if self.config.warnings != accepted.config().warnings {
            lines.push(format!("Warning presentation: {:?}", self.config.warnings));
        }
        self.describe_channels(accepted.config(), lines);
        if self.config.ble != accepted.config().ble {
            lines.push(format!(
                "BLE settings: {:?}; physical connection status is unavailable in this browser.",
                self.config.ble
            ));
        }
        if self.config.led != accepted.config().led {
            lines.push(format!(
                "RGB indicator settings: {:?}; live timing uses the accepted settings until repair.",
                self.config.led
            ));
        }
        if self.config.reduced_motion != accepted.config().reduced_motion {
            lines.push(format!(
                "Reduced motion: {}; diagnostic uses the accepted global motion setting.",
                self.config.reduced_motion
            ));
        }
        for view in &self.config.views {
            if accepted.config().views.iter().find(|candidate| candidate.id == view.id) != Some(view) {
                lines.push(format!("View {} name: {:?}", view.id, view.name));
            }
        }
        if self.config.boot_view != accepted.config().boot_view {
            lines.push(format!("Boot view: {}", self.config.boot_view));
        }
    }

    /// Appends changed history lengths in seconds and source settings to `lines`, comparing with `accepted`.
    ///
    /// A rejected zero-second history remains visible alongside the accepted duration.
    /// See [`invalid_history_and_shared_issue_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
    fn describe_channels(
        &self,
        accepted: &Config,
        lines: &mut Vec<String>,
    ) {
        for ((channel, (history, original)), (source, previous)) in Channel::ALL
            .into_iter()
            .zip(self.config.history_seconds.iter().zip(&accepted.history_seconds))
            .zip(self.config.sources.iter().zip(&accepted.sources))
        {
            if history != original {
                lines.push(format!(
                    "{} shared history: {history} seconds; diagnostic uses the last accepted {original} seconds.",
                    channel.label()
                ));
            }
            if source != previous {
                lines.push(format!("{} source: {source:?}", channel.label()));
            }
        }
    }
}

/// Render each in-bounds placement independently so overlaps remain visible.
///
/// Unsafe numeric/style fields use explicit safe display fallbacks. All labels
/// (including over-capacity input) are drawn separately under clipping.
/// Returns a safe one-widget rendering fixture from `accepted` and candidate `widget`, or `None` for missing geometry
/// or projection/admission failure. The fixture is never used as proof of the original rejected candidate.
#[cfg(test)]
/// A nonfinite reference is replaced in the projection without changing the source widget.
/// See [`review_reference_projection_bounds_only_manual_and_always_bounds_nonfinite`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
pub(crate) fn isolated_widget(
    accepted: &ValidatedConfig,
    widget: &Widget,
) -> Option<ValidatedConfig> {
    isolated_widget_in(
        accepted,
        widget,
        accepted.config().view_orientation(widget.view)?.geometry(),
    )
}

/// Returns a validated one-widget display projection of `widget` in `geometry`, borrowing accepted global
/// acquisition settings from `accepted`.
///
/// Clamps placement, substitutes invalid numeric/contrast settings and disables
/// warnings; rejected text/colors are drawn separately by the diagnostic renderer. Returns `None` if construction
/// fails.
///
/// A nonfinite reference is replaced in the projection without changing the source widget.
/// See [`review_reference_projection_bounds_only_manual_and_always_bounds_nonfinite`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
pub(crate) fn isolated_widget_in(
    accepted: &ValidatedConfig,
    widget: &Widget,
    geometry: Geometry,
) -> Option<ValidatedConfig> {
    let mut config = accepted.config().clone();
    // Use accepted acquisition/style fallbacks without requiring the rejected
    // candidate's view identity to exist in the accepted document.
    let mut view = config.views.first()?.clone();
    view.id = widget.view;
    view.orientation = Some(match geometry {
        Geometry::Landscape => Orientation::Landscape,
        Geometry::Portrait => Orientation::Portrait,
    });
    config.views.clear();
    config.views.push(view).ok()?;
    config.boot_view = widget.view;
    config.widgets.clear();
    let mut safe = widget.clone();
    let layout = config.view_orientation(widget.view)?.geometry();
    safe.placement.column = safe
        .placement
        .column
        .min(layout.columns().checked_sub(safe.placement.span.columns())?);
    safe.placement.row = safe
        .placement
        .row
        .min(layout.rows().checked_sub(safe.placement.span.rows())?);
    safe.label = "INVALID".try_into().ok()?;
    safe.display.decimals = safe.display.decimals.min(3);
    let Some(channel) = safe.channel.scalar() else {
        // This is a disposable diagnostic projection; the full rejected widget stays in the editor.
        let mut projection = default_ignition_widget(safe.id, safe.view, safe.placement);
        projection.label = safe.label;
        projection.display.decimals = safe.display.decimals;
        projection.warning.enabled = false;
        if safe.advanced.readout.compatible_widget(safe.channel) {
            projection.advanced.readout = safe.advanced.readout;
        }
        config.widgets.push(projection).ok()?;
        return validate(config).ok();
    };
    safe.display.afr = (safe.display.afr.enabled() && safe.channel == WidgetChannel::Lambda).into();
    if !safe.gauge.valid(channel) {
        let kind = safe.gauge.kind;
        safe.gauge = Gauge::for_channel(channel);
        safe.gauge.kind = kind;
    }
    let (low, high) = safe.channel.domain();
    if let GraphRange::Fixed { min, max } = safe.display.graph_range
        && (!min.is_finite() || !max.is_finite() || min < low || max > high || min >= max)
    {
        safe.display.graph_range = GraphRange::Auto;
    }
    safe.colors = WidgetColors::default();
    let defaults = AdvancedDisplay::for_channel(channel, safe.display.afr.enabled());
    if !safe.advanced.readout.compatible_widget(safe.channel) {
        safe.advanced.readout = defaults.readout;
    }
    safe.display.afr = safe.advanced.readout.includes_afr().into();
    if safe.channel != WidgetChannel::Boost {
        safe.advanced.secondary = Secondary::None;
    }
    if safe.advanced.smoothing_ms != 0 && !(50..=5000).contains(&safe.advanced.smoothing_ms) {
        safe.advanced.smoothing_ms = 0;
    }
    if !(100..=60000).contains(&safe.advanced.peak_hold_ms) {
        safe.advanced.peak_hold_ms = 750;
    }
    if !safe.advanced.reference.is_finite()
        || (safe.advanced.reference_mode == ReferenceMode::Manual && !(low..=high).contains(&safe.advanced.reference))
    {
        safe.advanced.reference_mode = ReferenceMode::Off;
        safe.advanced.reference = 0.;
    }
    // Preserve band count/colour inspection while projecting endpoints to
    // bounded ordered lanes. The raw RGB565 colours are reapplied only through
    // draw_diagnostic_widget, never used as a validation proof.
    let mut bands = safe.advanced.bands().to_vec();
    if !valid_bands(&bands, low, high) {
        let count = u16::try_from(bands.len()).ok()?;
        // Empty sets are valid. Keep the two original rounding steps at each interior boundary.
        let width = (high - low) / f32::from(count);
        for (index, band) in (0..count).zip(&mut bands) {
            let next = index.strict_add(1);
            let start = f32::from(index) * width;
            let end = f32::from(next) * width;
            band.min = low + start;
            band.max = if next == count { high } else { low + end };
        }
    }
    for band in &mut bands {
        band.color = safe.colors.gauge;
    }
    safe.advanced.set_bands(&bands).ok()?;
    safe.warning = default_widget_for_channel(safe.channel, safe.id, safe.view, safe.placement).warning;
    safe.warning.enabled = false;
    config.widgets.push(safe).ok()?;
    validate(config).ok()
}

/// Returns explicit advanced-setting fallback descriptions for invalid `widget` readout, smoothing, markers or bands.
///
/// Does not alter the widget; finite inactive references are retained and therefore receive no fallback note.
///
/// A nonfinite reference is replaced in the projection without changing the source widget.
/// See [`review_reference_projection_bounds_only_manual_and_always_bounds_nonfinite`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
fn projection_notes(widget: &Widget) -> Vec<String> {
    let mut notes = Vec::new();
    let advanced = widget.advanced;
    let (low, high) = widget.channel.domain();
    let mut add = |field: &str, fallback: &str| {
        notes.push(format!(
            "Widget {} {field}: diagnostic uses {fallback}; rejected input remains stored.",
            widget.id
        ));
    };
    if widget.channel == WidgetChannel::IgnitionRetard {
        add(
            "group settings",
            "a bounded four-cylinder projection with scalar features disabled",
        );
    }
    if !advanced.readout.compatible_widget(widget.channel) {
        add("readout", "the channel's default unit");
    }
    if widget.channel != WidgetChannel::Boost && advanced.secondary != Secondary::None {
        add("secondary unit", "no secondary");
    }
    if advanced.smoothing_ms != 0 && !(50..=5000).contains(&advanced.smoothing_ms) {
        add("smoothing", "Off");
    }
    if !(100..=60000).contains(&advanced.peak_hold_ms) {
        add("peak hold", "750 ms");
    }
    if !advanced.reference.is_finite()
        || (advanced.reference_mode == ReferenceMode::Manual && !(low..=high).contains(&advanced.reference))
    {
        add("reference", "Off");
    }
    if !valid_bands(advanced.bands(), low, high) {
        add(
            "band bounds/order",
            "equal ordered lanes in the canonical channel domain, retaining raw colours",
        );
    }
    notes
}

/// Returns whether `bands` are ordered, finite, nonempty intervals within `low` through `high`.
/// Adjacent endpoints may touch. An empty set needs no replacement.
///
///
/// Two bands may share an endpoint, but even a one-step overlap fails.
/// See [`touching_bands_are_distinct_from_overlap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/rejections.rs).
fn valid_bands(
    bands: &[Band],
    low: f32,
    high: f32,
) -> bool {
    bands.iter().all(|band| {
        band.min.is_finite() && band.max.is_finite() && band.min >= low && band.max <= high && band.min < band.max
    }) && bands
        .windows(2)
        .all(|pair| matches!(pair,[left,right] if left.max<=right.min))
}

#[cfg(test)]
mod tests {
    //! Diagnostic projection preserves inactive finite values while isolating unsafe numeric rendering inputs.
    use dashboard_config::default_config;

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Only Manual enforces channel reference bounds, while every mode projects nonfinite references to Off/zero.
    /// Returns unit after checking all cases.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    fn review_reference_projection_bounds_only_manual_and_always_bounds_nonfinite() -> Result<(), String> {
        let accepted = validate(default_config()).checked()?;
        let mut widget = accepted.config().widgets.first().checked()?.clone();
        for mode in [ReferenceMode::Off, ReferenceMode::Zero] {
            widget.advanced.reference_mode = mode;
            widget.advanced.reference = 999.;
            let projected = isolated_widget(&accepted, &widget).checked()?;
            check_eq!(
                projected.config().widgets.first().checked()?.advanced.reference_mode,
                mode
            );
            check_eq!(
                projected
                    .config()
                    .widgets
                    .first()
                    .checked()?
                    .advanced
                    .reference
                    .to_bits(),
                999.0_f32.to_bits()
            );
            check!(
                !projection_notes(&widget)
                    .iter()
                    .any(|line| line.contains(" reference:"))
            );
        }
        widget.advanced.reference_mode = ReferenceMode::Manual;
        let projected = isolated_widget(&accepted, &widget).checked()?;
        check_eq!(
            projected.config().widgets.first().checked()?.advanced.reference_mode,
            ReferenceMode::Off
        );
        check!(
            projection_notes(&widget)
                .iter()
                .any(|line| line.contains(" reference:"))
        );
        for mode in [ReferenceMode::Off, ReferenceMode::Zero, ReferenceMode::Manual] {
            for number in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                widget.advanced.reference_mode = mode;
                widget.advanced.reference = number;
                let invalid = isolated_widget(&accepted, &widget).checked()?;
                check_eq!(
                    invalid.config().widgets.first().checked()?.advanced.reference_mode,
                    ReferenceMode::Off
                );
                check_eq!(
                    invalid.config().widgets.first().checked()?.advanced.reference.to_bits(),
                    0.0_f32.to_bits()
                );
                check!(
                    projection_notes(&widget)
                        .iter()
                        .any(|line| line.contains(" reference:"))
                );
            }
        }
        Ok(())
    }

    /// Returns unit when raw errors fill the shared cap and all later semantic issues are counted.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    #[test]
    fn invalid_history_and_shared_issue_limit() -> Result<(), String> {
        let accepted = validate(default_config()).checked()?;
        let mut config = accepted.config().clone();
        *config.history_seconds.first_mut().checked()? = 0;
        let mut draft = Draft {
            config,
            raw: Vec::new(),
            error: EditorError::InvalidDraft,
        };
        let semantic = draft.validation_report();
        check!(!semantic.issues.is_empty());
        check!(
            draft
                .descriptions(&accepted)
                .iter()
                .any(|line| line.contains("shared history: 0 seconds"))
        );
        draft.raw = vec![
            RawInput {
                field: RawField::ControlHoldMilliseconds,
                text: "invalid".into()
            };
            129
        ];
        let report = draft.validation_report();
        check_eq!(report.raw_errors.len(), 128);
        check!(report.issues.is_empty());
        check_eq!(report.omitted, semantic.issues.len().strict_add(1));

        Ok(())
    }

    /// Returns unit when adjacent endpoints may touch but overlap and NaN fail.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    #[test]
    fn touching_bands_are_distinct_from_overlap() -> Result<(), String> {
        let mut lower = Band::EMPTY;
        lower.min = 0.0;
        lower.max = 1.0;
        let mut upper = Band::EMPTY;
        upper.min = 1.0;
        upper.max = 2.0;
        check!(valid_bands(&[lower, upper], 0.0, 2.0));
        upper.min = 1.0_f32.next_down();
        check!(!valid_bands(&[lower, upper], 0.0, 2.0));
        upper.min = f32::NAN;
        check!(!valid_bands(&[lower, upper], 0.0, 2.0));

        Ok(())
    }
}
