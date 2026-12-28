//! Shared candidate traversal, precise invalid-field locations and immutable admission proof.
//! The same ordered visitor supports first-error firmware admission and full editor repair lists.
use core::fmt::{self, Display, Formatter};
use core::ops::ControlFlow;

use crate::{
    Applicability,
    BLE_CONNECT_TIMEOUT_MAX_MS,
    BLE_CONNECT_TIMEOUT_MIN_MS,
    BLE_POLL_GAP_MAX_MS,
    BLE_POLL_GAP_MIN_MS,
    BLE_RESPONSE_TIMEOUT_MAX_MS,
    BLE_RESPONSE_TIMEOUT_MIN_MS,
    CATALOGUE_VERSION,
    CacheIdentityStatus,
    Channel,
    ColorRole,
    Config,
    ConfigCacheIdentity,
    ControlAction,
    ControlError,
    ControlPage,
    DefinitionId,
    GraphRange,
    IgnitionWarningPresentation,
    LimitMode,
    MAX_VIEW_NAME_BYTES,
    MAX_VIEWS,
    MAX_WARNING_MESSAGE_BYTES,
    PeakSelection,
    Poll,
    ReferenceMode,
    Route,
    Secondary,
    VERSION,
    WarningSettings,
    Widget,
    WidgetChannel,
    definition,
    minimum_period,
};
#[path = "fuel.rs"]
mod fuel;
#[path = "slot.rs"]
mod slot;
pub use self::slot::ConfigSlot;

/// Stable validation category; [`Field`] and candidate coordinates supply the precise context.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ErrorCode, default_config, validate};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// assert_eq!(
///     validate(draft).err().map(|error| error.code),
///     Some(ErrorCode::Reference),
///     "unknown boot view"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// Unsupported dashboard or catalogue version.
    Version,
    /// Required collection is empty.
    Empty,
    /// Reused view/widget ID.
    Duplicate,
    /// Missing reference or unreachable required action.
    Reference,
    /// Empty, blank, oversized or non-printable-ASCII text where disallowed.
    Text,
    /// Numeric, geometric, timing or collection bound violated; includes nonfinite numbers.
    Bounds,
    /// Widget occupancy or ordered gauge bands overlap.
    Overlap,
    /// Field combination is incompatible with its channel, screen or policy.
    Incompatible,
    /// Editable source metadata differs from its closed catalogue definition.
    SourceMetadata,
    /// Finite warning endpoints lack the required hysteresis ordering.
    Hysteresis,
    /// Fuel composition/ratio/reference assumptions are inconsistent.
    FuelBasis,
    /// Required foreground/background pair lacks the configured contrast floor.
    Contrast,
}

/// Repair field, including bounded subcoordinates for bands, controls and LED patterns.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Field, default_config, validate};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// assert_eq!(
///     validate(draft).err().map(|error| error.field),
///     Some(Field::BootView),
///     "repair the selected view"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Ignition popup presentation; scalar widgets require Global.
    IgnitionWarningPresentation,
    /// Warning data-mode applicability; ignition currently permits `DemoOnly`.
    WarningApplicability,
    /// Historical graph enable flag.
    Graph,
    /// Accumulated average enable flag.
    Average,
    /// Accumulated extrema enable flag.
    Extrema,
    /// Trend enable flag.
    Trend,
    /// Widget presentation family.
    GaugeKind,
    /// Warning-rule participation flag.
    WarningEnabled,
    /// Peak marker selection.
    PeakMode,
    /// Reference marker selection.
    ReferenceMode,

    /// BLE address/type/enable combination, displayed at the address field.
    BlePeer,
    /// BLE connection deadline in milliseconds.
    BleConnectTimeout,
    /// BLE response deadline in milliseconds.
    BleResponseTimeout,
    /// BLE inter-transaction gap in milliseconds.
    BlePollGap,
    /// Input binding/reachability coordinate.
    Controls(
        /// Specific page/button/gesture or global control failure.
        ControlError,
    ),
    /// Dashboard payload schema revision.
    Version,
    /// Documentary source catalogue revision.
    CatalogueVersion,
    /// Root named-view collection.
    Views,
    /// A view's nonzero unique ID.
    ViewId,
    /// A view's printable nonblank name.
    ViewName,
    /// Initial selected view reference.
    BootView,
    /// A widget's nonzero globally unique ID.
    WidgetId,
    /// A widget's referenced view ID.
    WidgetView,
    /// Widget grid rectangle or overlap.
    Placement,
    /// Widget printable label and span-dependent length.
    Label,
    /// Decimal precision.
    Decimals,
    /// AFR/channel/readout consistency.
    Afr,
    /// Primary readout units and channel compatibility.
    Readout,
    /// Optional secondary pressure units.
    Secondary,
    /// Numeric smoothing time constant.
    Smoothing,
    /// Peak-hold duration.
    PeakHold,
    /// Manual reference value or finite dormant value.
    Reference,
    /// Active band count or out-of-range band edit index.
    BandCount,
    /// Optional short band text.
    BandLabel(
        /// Zero-based active band index.
        u8,
    ),
    /// Band lower canonical endpoint.
    BandMinimum(
        /// Zero-based active band index.
        u8,
    ),
    /// Band upper endpoint or within-band ordering.
    BandMaximum(
        /// Zero-based active band index.
        u8,
    ),
    /// Band ordering/overlap with its predecessor.
    BandOrder(
        /// Zero-based later band index.
        u8,
    ),
    /// Band/track contrast.
    BandColor(
        /// Zero-based active band index.
        u8,
    ),
    /// Per-channel history duration.
    HistorySeconds(
        /// Channel whose indexed duration needs repair.
        Channel,
    ),
    /// Upper warning trigger edge or non-window canonical zero.
    WarningTriggerHigh,
    /// Upper warning clear edge or non-window canonical zero.
    WarningClearHigh,
    /// Warning snooze duration.
    WarningSnooze,
    /// Missing onboard acknowledgment action for enabled latch/snooze behavior.
    WarningAcknowledge,
    /// RGB pattern brightness percentage.
    LedBrightness(
        /// `true` selects warning; `false` selects normal pattern.
        bool,
    ),
    /// RGB pattern period.
    LedPeriod(
        /// `true` selects warning; `false` selects normal pattern.
        bool,
    ),
    /// RGB blink on-percentage.
    LedOnPercent(
        /// `true` selects warning; `false` selects normal pattern.
        bool,
    ),
    /// Fixed graph endpoints or ordering.
    GraphRange,
    /// Gauge mode/range/channel compatibility.
    GaugeRange,
    /// Per-widget contrast role.
    Color(
        /// Foreground/decorative role that failed its required comparison.
        ColorRole,
    ),
    /// Shared warning-popup foreground/background contrast.
    WarningColors,
    /// Warning predicate/channel compatibility.
    WarningMode,
    /// Trigger threshold or lower trigger-window edge.
    WarningTrigger,
    /// Clear threshold, lower clear-window edge or hysteresis relation.
    WarningClear,
    /// Minimum qualifying load percentage.
    WarningLoad,
    /// Activation dwell in milliseconds.
    WarningOn,
    /// Clear dwell in milliseconds.
    WarningOff,
    /// Printable warning label.
    WarningMessage,
    /// Popup page interval.
    WarningPage,
    /// Catalogue definition/channel compatibility.
    SourceDefinition,
    /// Request metadata/catalogue mismatch.
    SourceAccess,
    /// Decoder metadata/catalogue mismatch.
    SourceDecoder,
    /// Evidence classification/catalogue mismatch.
    SourceEvidence,
    /// Explicit CAN route bounds/identity.
    SourceRoute,
    /// Poll interval or disabled-source scheduling.
    SourcePoll,
    /// Source freshness lifetime.
    SourceFreshness,
    /// Final or explicit stoichiometric air/fuel ratio.
    FuelRatio,
    /// Ethanol composition percentage.
    FuelPercent,
    /// Gasoline ratio or ordering against ethanol's ratio.
    FuelGasolineRatio,
    /// Ethanol stoichiometric ratio.
    FuelEthanolRatio,
    /// Gasoline density.
    FuelGasolineDensity,
    /// Ethanol density.
    FuelEthanolDensity,
    /// Shared density temperature or measured-volume reference requirement.
    FuelReference,
}

/// First-error-compatible diagnostic carrying candidate IDs, which may themselves be invalid.
/// Use [`ValidationIssue::location`] when duplicate IDs require unambiguous editor selection.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Field, ValidationError, default_config, validate};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// let failure: Option<ValidationError> = validate(draft).err();
/// assert_eq!(
///     failure.map(|error| (error.field, error.widget)),
///     Some((Field::BootView, None)),
///     "root failure has no widget"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidationError {
    /// Failure category.
    pub code: ErrorCode,
    /// Specific repair field.
    pub field: Field,
    /// Candidate view ID when applicable; not a validated reference/index.
    pub view: Option<u8>,
    /// Candidate widget ID when applicable; may be zero or duplicated.
    pub widget: Option<u16>,
    /// Owning channel when applicable.
    pub channel: Option<Channel>,
}

/// Candidate list coordinates, independent of IDs that may be duplicated.
/// Field carries bounded band, control page/button/gesture and LED coordinates.
///
/// # Examples
///
/// ```
/// use core::ops::ControlFlow;
///
/// use dashboard_config::{ValidationLocation, default_config, visit_validation};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// let mut location = None;
/// let result = visit_validation(&draft, |issue| {
///     location = Some(issue.location);
///     ControlFlow::Break(())
/// });
/// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
/// let path: Option<ValidationLocation> = location;
/// assert_eq!(
///     path.map(|value| value.to_string()).as_deref(),
///     Some("/boot_view"),
///     "root repair path"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidationLocation {
    /// Candidate view-array index, only retained for unambiguous widget view references.
    view: Option<u8>,
    /// Candidate root widget-array index, independent of its ID.
    widget: Option<u8>,
    /// Owning source/history channel or widget channel.
    channel: Option<Channel>,
    /// Field and any bounded subcoordinate.
    field: Field,
}

impl ValidationLocation {
    /// Return a root-only coordinate for `field`, without view/widget/channel indices.
    ///
    /// Independent failures survive bad geometry and duplicate identifiers in
    /// [`independent_errors_survive_bad_geometry_references_and_duplicate_ids`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    const fn root(field: Field) -> Self {
        Self {
            view: None,
            widget: None,
            channel: None,
            field,
        }
    }

    /// Return the candidate view-array index, or `None` for root/ambiguous references.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ops::ControlFlow;
    ///
    /// use dashboard_config::{default_config, visit_validation};
    /// let mut draft = default_config();
    /// if let Some(view) = draft.views.first_mut() {
    ///     view.name.clear();
    /// }
    /// let mut location = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     location = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
    /// assert_eq!(
    ///     location.and_then(|value| dashboard_config::ValidationLocation::view_index(value)),
    ///     Some(0),
    ///     "empty name belongs to the first view"
    /// );
    /// draft.version = 0;
    /// let mut root = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     root = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "version error reported");
    /// assert!(
    ///     root.is_some_and(|location| {
    ///         dashboard_config::ValidationLocation::view_index(location).is_none()
    ///     }),
    ///     "a version error belongs to the whole document"
    /// );
    /// ```
    #[inline]
    #[must_use = "check for ambiguous or absent view context"]
    pub fn view_index(self) -> Option<usize> { self.view.map(usize::from) }

    /// Return the candidate root widget-array index, or `None` outside widget validation.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ops::ControlFlow;
    ///
    /// use dashboard_config::{default_config, visit_validation};
    /// let mut draft = default_config();
    /// if let Some(widget) = draft.widgets.first_mut() {
    ///     widget.id = 0;
    /// }
    /// let mut location = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     location = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
    /// assert_eq!(
    ///     location.and_then(|value| dashboard_config::ValidationLocation::widget_index(value)),
    ///     Some(0),
    ///     "index survives a missing ID"
    /// );
    /// draft.version = 0;
    /// let mut root = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     root = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "version error reported");
    /// assert!(
    ///     root.is_some_and(|location| {
    ///         dashboard_config::ValidationLocation::widget_index(location).is_none()
    ///     }),
    ///     "a version error belongs to the whole document"
    /// );
    /// ```
    #[inline]
    #[must_use = "identify the draft widget by array position"]
    pub fn widget_index(self) -> Option<usize> { self.widget.map(usize::from) }

    /// Return the stable owning-channel array index, or `None` without channel context.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ops::ControlFlow;
    ///
    /// use dashboard_config::{default_config, visit_validation};
    /// let mut draft = default_config();
    /// if let Some(seconds) = draft.history_seconds.first_mut() {
    ///     *seconds = 0;
    /// }
    /// let mut location = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     location = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
    /// assert_eq!(
    ///     location.and_then(|value| dashboard_config::ValidationLocation::channel_index(value)),
    ///     Some(0),
    ///     "first channel has invalid history"
    /// );
    /// draft.version = 0;
    /// let mut root = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     root = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "version error reported");
    /// assert!(
    ///     root.is_some_and(|location| {
    ///         dashboard_config::ValidationLocation::channel_index(location).is_none()
    ///     }),
    ///     "a version error belongs to the whole document"
    /// );
    /// ```
    #[inline]
    #[must_use = "handle missing channel context before selecting a source"]
    pub const fn channel_index(self) -> Option<usize> {
        match self.channel {
            Some(channel) => Some(channel.index()),
            None => None,
        }
    }

    /// Return the specific repair field, including any band/control/LED subcoordinate.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ops::ControlFlow;
    ///
    /// use dashboard_config::{Field, default_config, visit_validation};
    /// let mut draft = default_config();
    /// draft.boot_view = 0;
    /// let mut location = None;
    /// let result = visit_validation(&draft, |issue| {
    ///     location = Some(issue.location);
    ///     ControlFlow::Break(())
    /// });
    /// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
    /// assert_eq!(
    ///     location.map(|value| dashboard_config::ValidationLocation::field(value)),
    ///     Some(Field::BootView),
    ///     "specific control for repair"
    /// );
    /// ```
    #[inline]
    #[must_use = "repair the indicated field"]
    pub const fn field(self) -> Field { self.field }
}

/// Formatting follows the JSON arrays: widgets are a root list.
/// No heap strings are retained or constructed by firmware validation.
impl Display for ValidationLocation {
    /// Write a JSON-style repair path to `f`; returns only sink formatting errors.
    /// Candidate list indices take precedence over IDs; no heap allocation is performed here.
    ///
    /// A debug tap and two LED periods map to their distinct JSON pointers in
    /// [`nested_locations_keep_led_control_and_band_coordinates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        if let Some(index) = self.widget {
            write!(f, "/widgets/{index}")?;
        } else if let Some(index) = self.view {
            write!(f, "/views/{index}")?;
        } else if let Some(channel) = self.channel {
            let group = if matches!(self.field, Field::HistorySeconds(_)) {
                "history_seconds"
            } else {
                "sources"
            };
            write!(f, "/{group}/{}", channel.index())?;
        } else {
            // Root fields need no array prefix.
        }
        let path = match self.field {
            Field::IgnitionWarningPresentation => "advanced/ignition_warning",
            Field::WarningApplicability => "warning/applicability",
            Field::Graph => "display/graph",
            Field::Average => "display/average",
            Field::Extrema => "display/extrema",
            Field::Trend => "display/trend",
            Field::GaugeKind => "gauge/kind",
            Field::WarningEnabled => "warning/enabled",
            Field::PeakMode => "advanced/peak_mode",
            Field::ReferenceMode => "advanced/reference_mode",

            Field::BlePeer => "ble/peer/address",
            Field::BleConnectTimeout => "ble/connect_timeout_ms",
            Field::BleResponseTimeout => "ble/response_timeout_ms",
            Field::BlePollGap => "ble/poll_gap_ms",
            Field::Version => "version",
            Field::CatalogueVersion => "catalogue_version",
            Field::Views => "views",
            Field::ViewId | Field::WidgetId => "id",
            Field::ViewName => "name",
            Field::BootView => "boot_view",
            Field::WidgetView => "view",
            Field::Placement => "placement",
            Field::Label => "label",
            Field::Decimals => "display/decimals",
            Field::Afr => "display/afr",
            Field::GraphRange => "display/graph_range",
            Field::GaugeRange => "gauge",
            Field::Readout => "advanced/readout",
            Field::Secondary => "advanced/secondary",
            Field::Smoothing => "advanced/smoothing_ms",
            Field::PeakHold => "advanced/peak_hold_ms",
            Field::Reference => "advanced/reference",
            Field::BandCount => "advanced/bands",
            Field::BandLabel(index) => return write!(f, "/advanced/bands/{index}/label"),
            Field::BandMinimum(index) | Field::BandOrder(index) => {
                return write!(f, "/advanced/bands/{index}/min");
            }
            Field::BandMaximum(index) => return write!(f, "/advanced/bands/{index}/max"),
            Field::BandColor(index) => return write!(f, "/advanced/bands/{index}/color"),
            Field::Color(role) => {
                let key = color_key(role);
                return write!(f, "/colors/{key}");
            }
            Field::HistorySeconds(_) => return Ok(()),
            Field::WarningTriggerHigh => "warning/trigger_high",
            Field::WarningClearHigh => "warning/clear_high",
            Field::WarningSnooze => "warning/snooze_s",
            Field::WarningAcknowledge => "warning/latch",
            Field::WarningMode => "warning/mode",
            Field::WarningTrigger => "warning/trigger",
            Field::WarningClear => "warning/clear",
            Field::WarningLoad => "warning/min_load_percent",
            Field::WarningOn => "warning/on_ms",
            Field::WarningOff => "warning/off_ms",
            Field::WarningMessage => "warning/message",
            Field::WarningPage => "warnings/page_ms",
            Field::WarningColors => "warning_colors",
            Field::LedBrightness(warning) => return write_led(f, warning, "brightness_percent"),
            Field::LedPeriod(warning) => return write_led(f, warning, "period_ms"),
            Field::LedOnPercent(warning) => return write_led(f, warning, "on_percent"),
            Field::SourceDefinition => "definition",
            Field::SourceAccess => "access",
            Field::SourceDecoder => "decoder",
            Field::SourceEvidence => "evidence",
            Field::SourceRoute => "route",
            Field::SourcePoll => "poll",
            Field::SourceFreshness => "freshness_ms",
            Field::FuelRatio => "fuel/Stoichiometric/ratio",
            Field::FuelPercent => "fuel/EthanolBlend/percent",
            Field::FuelGasolineRatio => "fuel/EthanolBlend/gasoline_stoich",
            Field::FuelEthanolRatio => "fuel/EthanolBlend/ethanol_stoich",
            Field::FuelGasolineDensity => "fuel/EthanolBlend/gasoline_density",
            Field::FuelEthanolDensity => "fuel/EthanolBlend/ethanol_density",
            Field::FuelReference => "fuel/EthanolBlend/density_reference",
            Field::Controls(cause) => return write_control(f, cause),
        };
        write!(f, "/{path}")
    }
}

/// Returns the JSON path suffix for the foreground or fill `role`.
///
/// Independent failures survive bad geometry and duplicate identifiers in
/// [`independent_errors_survive_bad_geometry_references_and_duplicate_ids`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
const fn color_key(role: ColorRole) -> &'static str {
    match role {
        ColorRole::Background => "background",
        ColorRole::Border => "border",
        ColorRole::Label => "label",
        ColorRole::Value => "value",
        ColorRole::Secondary => "secondary",
        ColorRole::Graph => "graph",
        ColorRole::Gauge => "gauge",
        ColorRole::Track => "track",
        ColorRole::Ticks => "ticks",
        ColorRole::Average => "average",
        ColorRole::Minimum => "minimum",
        ColorRole::Maximum => "maximum",
        ColorRole::Trend => "trend",
        ColorRole::Peak => "peak",
        ColorRole::WarningForeground => "warning/foreground",
        ColorRole::WarningBackground => "warning/background",
    }
}

/// Writes `key` below the warning or normal LED pattern selected by `warning`.
///
/// # Errors
/// Returns any formatting error from `formatter` after possible partial output.
///
/// A debug tap and two LED periods map to their distinct JSON pointers in
/// [`nested_locations_keep_led_control_and_band_coordinates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
fn write_led(
    formatter: &mut Formatter<'_>,
    warning: bool,
    key: &str,
) -> fmt::Result {
    let pattern = if warning { "warning" } else { "normal" };
    write!(formatter, "/led/{pattern}/{key}")
}

/// Writes the repair path for the control binding identified by `cause`.
///
/// # Errors
/// Returns any formatting error from `formatter` after possible partial output.
///
/// A debug tap and two LED periods map to their distinct JSON pointers in
/// [`nested_locations_keep_led_control_and_band_coordinates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
fn write_control(
    formatter: &mut Formatter<'_>,
    cause: ControlError,
) -> fmt::Result {
    match cause {
        ControlError::HoldDuration => formatter.write_str("/controls/hold_ms"),
        ControlError::ReservedRecovery { page } => {
            write!(formatter, "/controls/screens/{}/buttons/3/hold", page.index())
        }
        ControlError::IncompatibleButton { page, button, hold } => {
            write!(
                formatter,
                "/controls/screens/{}/buttons/{}/{}",
                page.index(),
                button.index(),
                if hold { "hold" } else { "tap" }
            )
        }
        ControlError::IncompatibleEncoderClick { page } => {
            write!(formatter, "/controls/screens/{}/encoder_click", page.index())
        }
        ControlError::IncompatibleEncoderRotation { page } => {
            write!(formatter, "/controls/screens/{}/encoder_rotation", page.index())
        }
        ControlError::UnreachableScreen { page } => write!(formatter, "/controls/screens/{}", page.index()),
        ControlError::MissingViewNavigation => formatter.write_str("/controls/screens/0/buttons"),
    }
}

/// Complete repair issue combining compatibility error IDs with unambiguous candidate coordinates.
///
/// # Examples
///
/// ```
/// use core::ops::ControlFlow;
///
/// use dashboard_config::{ValidationIssue, default_config, visit_validation};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// let mut location = None;
/// let result = visit_validation(&draft, |issue: ValidationIssue| {
///     location = Some(issue.location);
///     ControlFlow::Break(())
/// });
/// assert_eq!(result, ControlFlow::Break(()), "stop after the first error");
/// assert_eq!(
///     location.map(|value| value.to_string()).as_deref(),
///     Some("/boot_view"),
///     "visitor supplies a repair path"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidationIssue {
    /// Category, field and candidate identity values.
    pub error: ValidationError,
    /// Candidate array/subfield coordinate for editor navigation.
    pub location: ValidationLocation,
}

impl ValidationError {
    /// Returns a `code` at `field`, preserving `widget` IDs even when missing or duplicated.
    ///
    /// Bad placement precedes a later empty label in
    /// [`visitor_first_error_matches_borrowed_validator`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    const fn widget(
        widget: &Widget,
        code: ErrorCode,
        field: Field,
    ) -> Self {
        Self {
            code,
            field,
            view: Some(widget.view),
            widget: Some(widget.id),
            channel: widget.channel.scalar(),
        }
    }

    /// Return root-level `code`/`field` failure; callers add applicable IDs/channel context.
    ///
    /// Independent failures survive bad geometry and duplicate identifiers in
    /// [`independent_errors_survive_bad_geometry_references_and_duplicate_ids`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    pub(crate) const fn new(
        code: ErrorCode,
        field: Field,
    ) -> Self {
        Self {
            code,
            field,
            view: None,
            widget: None,
            channel: None,
        }
    }
}

/// Immutable proof that every editable field passed the shared validation.
///
/// # Examples
///
/// Change a draft and validate it again before replacing an admitted document.
///
/// ```
/// use dashboard_config::{ValidatedConfig, default_config, validate};
///
/// let admitted: ValidatedConfig = validate(default_config())?;
/// let mut draft = admitted.config().clone();
/// draft.boot_view = 0;
/// assert!(validate(draft).is_err(), "view ID zero is reserved");
/// assert_ne!(admitted.config().boot_view, 0, "the admitted view survived");
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
///
/// Shared access cannot mutate an admitted view.
/// ```compile_fail,E0594
/// let config = dashboard_config::validate(dashboard_config::default_config())?;
/// config.config().boot_view = 200;
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
/// Admission metadata cannot be constructed by a caller.
/// ```compile_fail,E0451
/// let config = dashboard_config::ValidatedConfig {
///     config: dashboard_config::default_config(),
///     stoich: f32::NAN,
///     cache_identity: None,
///     cache_status: dashboard_config::CacheIdentityStatus::Untracked,
/// };
/// assert!(config.stoich().is_nan(), "forged ratio");
/// ```
#[derive(Clone, Debug)]
pub struct ValidatedConfig {
    /// Admitted immutable candidate; mutation requires new validation.
    config: Config,
    /// Validated finite stoichiometric air/fuel mass ratio, 5..=25.
    stoich: f32,
    /// Process-local exact cache key; `None` requires cache bypass.
    cache_identity: Option<ConfigCacheIdentity>,
    /// Distinguishes never-issued storage from permanent global issuer exhaustion.
    cache_status: CacheIdentityStatus,
}

// Config storage plus runtime proof metadata; whole-image checks run separately.
#[cfg(target_pointer_width = "32")]
/// Target storage ceiling for model plus admission/cache metadata; not whole-image headroom.
const _: () = assert!(
    size_of::<ValidatedConfig>() <= 14_608,
    "admitted configuration exceeds the boot budget"
);

impl PartialEq for ValidatedConfig {
    /// Return semantic equality with `other`, ignoring runtime cache-key/status differences.
    ///
    /// Exhaustion disables reuse while preserving admitted settings in
    /// [`actual_issuance_failure_preserves_validation_and_semantic_equality`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    #[inline]
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        self.config == other.config && self.stoich == other.stoich
    }
}

impl ValidatedConfig {
    /// Validate borrowed `config` and return admitted stoichiometric ratio or the first failure.
    /// Does not issue a cache key or mutate the candidate. First-error order matches the full visitor.
    ///
    /// # Errors
    /// Returns the first rejection. Without an admitted ratio, publication also fails closed.
    ///
    /// Bad placement precedes a later empty label in
    /// [`visitor_first_error_matches_borrowed_validator`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    pub(super) fn validate_ref(config: &Config) -> Result<f32, ValidationError> {
        let mut first = None;
        let result = visit_validation(config, |issue| {
            first = Some(issue.error);
            ControlFlow::Break(())
        });
        if let Some(error) = first {
            return Err(error);
        }
        result
            .continue_value()
            .flatten()
            .ok_or_else(|| ValidationError::new(ErrorCode::Bounds, Field::FuelRatio))
    }

    /// Return the exact process-local cache key or `None` when caching must be bypassed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// let accepted: dashboard_config::ValidatedConfig = validate(default_config())?;
    /// assert_eq!(
    ///     accepted.cache_identity(),
    ///     accepted.clone().cache_identity(),
    ///     "clones preserve cache provenance"
    /// );
    /// assert_eq!(
    ///     accepted.cache_identity().is_none(),
    ///     accepted.cache_identity_status() == dashboard_config::CacheIdentityStatus::Exhausted,
    ///     "an admitted configuration bypasses caching exactly when keys run out"
    /// );
    /// # Ok::<(), dashboard_config::ValidationError>(())
    /// ```
    #[inline]
    #[must_use = "bypass caching when the issuer is exhausted"]
    pub const fn cache_identity(&self) -> Option<ConfigCacheIdentity> { self.cache_identity }

    /// Return why an exact cache key is present or unavailable; does not change validation status.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// let accepted: dashboard_config::ValidatedConfig = validate(default_config())?;
    /// assert_eq!(
    ///     accepted.cache_identity_status(),
    ///     dashboard_config::CacheIdentityStatus::Tracked,
    ///     "a fresh process issues a key"
    /// );
    /// # Ok::<(), dashboard_config::ValidationError>(())
    /// ```
    #[inline]
    #[must_use = "distinguish exhaustion from unpublished storage"]
    pub const fn cache_identity_status(&self) -> CacheIdentityStatus { self.cache_status }

    /// Attempt fresh global issuance after admission; exhaustion preserves valid configuration.
    ///
    /// Exhaustion disables reuse while preserving admitted settings in
    /// [`actual_issuance_failure_preserves_validation_and_semantic_equality`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    fn publish_identity(&mut self) { self.publish_issued(ConfigCacheIdentity::issue()); }

    /// Apply `issued` atomically under exclusive borrow; absence clears the key and marks exhaustion.
    /// Existing configuration and stoichiometry remain unchanged.
    ///
    /// Exhaustion disables reuse while preserving admitted settings in
    /// [`actual_issuance_failure_preserves_validation_and_semantic_equality`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    const fn publish_issued(
        &mut self,
        issued: Option<ConfigCacheIdentity>,
    ) {
        if let Some(identity) = issued {
            self.cache_identity = Some(identity);
            self.cache_status = CacheIdentityStatus::Tracked;
        } else {
            self.cache_identity = None;
            self.cache_status = CacheIdentityStatus::Exhausted;
        }
    }

    /// Return immutable admitted model data; no mutable accessor can invalidate the proof.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// let accepted: dashboard_config::ValidatedConfig = validate(default_config())?;
    /// assert_eq!(accepted.config().boot_view, 1, "initial selection");
    /// # Ok::<(), dashboard_config::ValidationError>(())
    /// ```
    #[inline]
    #[must_use = "borrow the admitted settings without editing the proof"]
    pub const fn config(&self) -> &Config { &self.config }

    /// Return admitted stoichiometric air/fuel mass ratio; not a measured lambda/AFR target.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// let accepted: dashboard_config::ValidatedConfig = validate(default_config())?;
    /// assert_eq!(
    ///     accepted.stoich().to_bits(),
    ///     14.7_f32.to_bits(),
    ///     "gasoline equivalence"
    /// );
    /// # Ok::<(), dashboard_config::ValidationError>(())
    /// ```
    #[inline]
    #[must_use = "use the admitted ratio for AFR conversion"]
    pub const fn stoich(&self) -> f32 { self.stoich }
}

/// Return whether `value` is finite and inclusively within caller-supplied `min`, `max`.
/// Endpoints are not independently validated; reversed/NaN endpoints naturally reject values.
///
/// Out-of-domain dormant thresholds fail admission in
/// [`thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
fn in_range(
    value: f32,
    min: f32,
    max: f32,
) -> bool {
    value.is_finite() && value >= min && value <= max
}

/// Return whether `text` is nonempty printable ASCII, at most `max` bytes and not all spaces.
///
/// Invalid labels and duplicated identities are distinguished in
/// [`ids_labels_messages_and_field_locations_are_explicit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
fn text_valid(
    text: &str,
    max: usize,
) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.bytes().all(|byte| (32..=126).contains(&byte))
        && text.bytes().any(|byte| byte != b' ')
}

/// Consume candidate `config` and return immutable admission proof or its first validation error.
///
/// Validation is bounded by eight views and sixty-four widget instances; quadratic ID checks
/// use no secondary heap. Cache-key exhaustion preserves success with caching disabled.
///
/// # Errors
///
/// Return the first invalid field or inconsistent combination. No cache key
/// is issued for a rejected draft.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
///
/// let mut draft = default_config();
/// assert!(validate(draft.clone()).is_ok(), "reviewed defaults");
/// draft.boot_view = 0;
/// assert!(validate(draft).is_err(), "missing boot view");
/// ```
#[inline]
pub fn validate(config: Config) -> Result<ValidatedConfig, ValidationError> {
    let stoich = ValidatedConfig::validate_ref(&config)?;
    let mut validated = ValidatedConfig {
        config,
        stoich,
        cache_identity: None,
        cache_status: CacheIdentityStatus::Untracked,
    };
    validated.publish_identity();
    Ok(validated)
}

/// Visit `config` in admission order, calling `emit` once per issue.
///
/// Returns `Break(())` immediately on cancellation, `Continue(Some(stoich))` on
/// success or `Continue(None)` after reporting errors. No cache key is issued.
/// Invalid and ambiguous placements cannot claim cells. Dormant fields still
/// undergo the checks applicable to their channel.
///
/// # Examples
///
/// ```
/// use core::ops::ControlFlow;
///
/// use dashboard_config::{Field, default_config, visit_validation};
/// let mut draft = default_config();
/// draft.boot_view = 0;
/// let mut fields = Vec::new();
/// let result = visit_validation(&draft, |issue| {
///     fields.push(issue.location.field());
///     ControlFlow::Continue(())
/// });
/// assert_eq!(
///     result,
///     ControlFlow::Continue(None),
///     "a missing boot view blocks admission"
/// );
/// assert_eq!(
///     fields,
///     [Field::BootView],
///     "diagnostics retain the exact repair field"
/// );
/// ```
#[inline]
pub fn visit_validation<Emit>(
    config: &Config,
    emit: Emit,
) -> ControlFlow<(), Option<f32>>
where
    Emit: FnMut(ValidationIssue) -> ControlFlow<()>,
{
    let mut visitor = Visitor { valid: true, emit };
    visitor.root(config)?;
    visitor.views(config)?;
    visitor.widgets(config)?;
    visitor.sources(config)?;
    let stoich = fuel::visit_stoichiometry(config.fuel, |error| {
        visitor.issue(ValidationLocation::root(error.field), error)
    })?;
    ControlFlow::Continue(if visitor.valid { stoich } else { None })
}

/// Tracks validity across checks even when the editor requests all diagnostics.
struct Visitor<Emit> {
    /// Cleared before the first callback, including on early cancellation.
    valid: bool,
    /// Receives issues in deterministic traversal order.
    emit: Emit,
}

impl<Emit> Visitor<Emit>
where
    Emit: FnMut(ValidationIssue) -> ControlFlow<()>,
{
    /// Attach `error` to candidate coordinates in `location`. Returns the callback's continuation.
    ///
    /// Bad placement precedes a later empty label in
    /// [`visitor_first_error_matches_borrowed_validator`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/validate.rs).
    fn issue(
        &mut self,
        location: ValidationLocation,
        error: ValidationError,
    ) -> ControlFlow<()> {
        self.valid = false;
        (self.emit)(ValidationIssue {
            error,
            location: ValidationLocation {
                field: error.field,
                ..location
            },
        })
    }

    /// Checks schema, BLE, controls, history and LEDs in `config`. Returns early if the callback breaks.
    ///
    /// Independent failures survive bad geometry and duplicate identifiers in
    /// [`independent_errors_survive_bad_geometry_references_and_duplicate_ids`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    fn root(
        &mut self,
        config: &Config,
    ) -> ControlFlow<()> {
        let error = ValidationError::new;
        let mut location = ValidationLocation::root(Field::Version);
        if config.version != VERSION {
            self.issue(location, error(ErrorCode::Version, Field::Version))?;
        }
        if config.catalogue_version != CATALOGUE_VERSION {
            self.issue(location, error(ErrorCode::Version, Field::CatalogueVersion))?;
        }
        if !config.ble.peer.valid(config.ble.enabled) {
            self.issue(location, error(ErrorCode::Bounds, Field::BlePeer))?;
        }
        for (value, min, max, field) in [
            (
                config.ble.connect_timeout_ms,
                BLE_CONNECT_TIMEOUT_MIN_MS,
                BLE_CONNECT_TIMEOUT_MAX_MS,
                Field::BleConnectTimeout,
            ),
            (
                config.ble.response_timeout_ms,
                BLE_RESPONSE_TIMEOUT_MIN_MS,
                BLE_RESPONSE_TIMEOUT_MAX_MS,
                Field::BleResponseTimeout,
            ),
            (
                config.ble.poll_gap_ms,
                BLE_POLL_GAP_MIN_MS,
                BLE_POLL_GAP_MAX_MS,
                Field::BlePollGap,
            ),
        ] {
            if !(min..=max).contains(&value) {
                self.issue(location, error(ErrorCode::Bounds, field))?;
            }
        }
        config.controls.visit_controls(|cause| {
            let code = match cause {
                ControlError::HoldDuration => ErrorCode::Bounds,
                ControlError::UnreachableScreen { page: _ } | ControlError::MissingViewNavigation => {
                    ErrorCode::Reference
                }
                ControlError::ReservedRecovery { page: _ }
                | ControlError::IncompatibleButton {
                    page: _,
                    button: _,
                    hold: _,
                }
                | ControlError::IncompatibleEncoderClick { page: _ }
                | ControlError::IncompatibleEncoderRotation { page: _ } => ErrorCode::Incompatible,
            };
            let field = Field::Controls(cause);
            self.issue(ValidationLocation::root(field), error(code, field))
        })?;
        for (channel, seconds) in Channel::ALL.into_iter().zip(&config.history_seconds) {
            location = ValidationLocation {
                channel: Some(channel),
                ..ValidationLocation::root(Field::Version)
            };
            if !(10..=900).contains(seconds) {
                self.issue(location, error(ErrorCode::Bounds, Field::HistorySeconds(channel)))?;
            }
        }
        location = ValidationLocation::root(Field::Version);
        for (warning, pattern) in [(false, config.led.normal), (true, config.led.warning)] {
            if pattern.brightness_percent > 100 {
                self.issue(location, error(ErrorCode::Bounds, Field::LedBrightness(warning)))?;
            }
            if !(200..=10_000).contains(&pattern.period_ms) {
                self.issue(location, error(ErrorCode::Bounds, Field::LedPeriod(warning)))?;
            }
            if !(10..=90).contains(&pattern.on_percent) {
                self.issue(location, error(ErrorCode::Bounds, Field::LedOnPercent(warning)))?;
            }
        }

        ControlFlow::Continue(())
    }

    /// Checks names, unique identities and boot selection in `config`. Returns early if the callback breaks.
    ///
    /// Invalid labels and duplicated identities are distinguished in
    /// [`ids_labels_messages_and_field_locations_are_explicit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    fn views(
        &mut self,
        config: &Config,
    ) -> ControlFlow<()> {
        let error = ValidationError::new;
        let mut location = ValidationLocation::root(Field::Version);
        if config.views.is_empty() {
            self.issue(location, error(ErrorCode::Empty, Field::Views))?;
        }
        for (index, view) in (0_u8..).zip(&config.views) {
            location = ValidationLocation {
                view: Some(index),
                ..ValidationLocation::root(Field::Version)
            };
            let at = |code, field| {
                ValidationError {
                    view: Some(view.id),
                    ..error(code, field)
                }
            };
            if view.id == 0 {
                self.issue(location, at(ErrorCode::Bounds, Field::ViewId))?;
            }
            if config
                .views
                .iter()
                .take(usize::from(index))
                .any(|previous| previous.id == view.id)
            {
                self.issue(location, at(ErrorCode::Duplicate, Field::ViewId))?;
            }
            if !text_valid(&view.name, MAX_VIEW_NAME_BYTES) {
                self.issue(location, at(ErrorCode::Text, Field::ViewName))?;
            }
        }
        location = ValidationLocation::root(Field::BootView);
        if !config.views.iter().any(|candidate| candidate.id == config.boot_view) {
            self.issue(location, error(ErrorCode::Reference, Field::BootView))?;
        }

        ControlFlow::Continue(())
    }

    /// Checks widgets in `config`, reserving cells only in uniquely identified views. Returns early if the callback
    /// breaks.
    ///
    /// Independent failures survive bad geometry and duplicate identifiers in
    /// [`independent_errors_survive_bad_geometry_references_and_duplicate_ids`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    fn widgets(
        &mut self,
        config: &Config,
    ) -> ControlFlow<()> {
        let mut occupied = [0_u8; MAX_VIEWS];
        for (index, widget) in (0_u8..).zip(&config.widgets) {
            let mut views = (0_u8..)
                .zip(&config.views)
                .filter(|&(_, candidate)| candidate.id == widget.view);
            let first = views.next();
            let unique = first.filter(|_| widget.view != 0 && views.next().is_none());
            let location = ValidationLocation {
                view: unique.map(|(position, _)| position),
                widget: Some(index),
                channel: widget.channel.scalar(),
                field: Field::Version,
            };
            let at = |code, field| ValidationError::widget(widget, code, field);
            if widget.id == 0 {
                self.issue(location, at(ErrorCode::Bounds, Field::WidgetId))?;
            }
            if config
                .widgets
                .iter()
                .take(usize::from(index))
                .any(|previous| previous.id == widget.id)
            {
                self.issue(location, at(ErrorCode::Duplicate, Field::WidgetId))?;
            }
            if first.is_none() {
                self.issue(location, at(ErrorCode::Reference, Field::WidgetView))?;
            }
            let geometry = first
                .and_then(|(_, view)| view.orientation)
                .unwrap_or(config.orientation)
                .geometry();
            let mask = widget.placement.occupied_in(geometry);
            if mask.is_none() {
                self.issue(location, at(ErrorCode::Bounds, Field::Placement))?;
            }
            // Only usable geometry and an unambiguous view may touch occupancy.
            if let (Some(position), Some(cells)) = (location.view_index(), mask)
                && let Some(claimed) = occupied.get_mut(position)
            {
                if *claimed & cells != 0 {
                    self.issue(location, at(ErrorCode::Overlap, Field::Placement))?;
                }
                *claimed |= cells;
            }
            if !text_valid(
                &widget.label,
                if widget.placement.span.columns() == 1 { 12 } else { 24 },
            ) {
                self.issue(location, at(ErrorCode::Text, Field::Label))?;
            }
            widget
                .colors
                .visit_invalid_roles(|role| self.issue(location, at(ErrorCode::Contrast, Field::Color(role))))?;
            self.display(widget, location)?;
            self.advanced(widget, location)?;
            self.warning(config, widget, location)?;
        }

        ControlFlow::Continue(())
    }

    /// Reports unsupported decorations and ranges of `widget` at `location`. Returns early if the callback breaks.
    ///
    /// Malformed widget settings reject the whole candidate in
    /// [`geometry_identity_text_and_numeric_errors_reject_the_whole_document`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    fn display(
        &mut self,
        widget: &Widget,
        location: ValidationLocation,
    ) -> ControlFlow<()> {
        let at = |code, field| ValidationError::widget(widget, code, field);
        if widget.channel.scalar().is_none() {
            for (enabled, field) in [
                (widget.display.graph, Field::Graph),
                (widget.display.average, Field::Average),
                (widget.display.extrema, Field::Extrema),
                (widget.display.trend.enabled(), Field::Trend),
                (!widget.gauge.kind.is_numeric(), Field::GaugeKind),
                (widget.advanced.smoothing_ms != 0, Field::Smoothing),
                (widget.advanced.peak_mode != PeakSelection::Off, Field::PeakMode),
                (
                    widget.advanced.reference_mode != ReferenceMode::Off,
                    Field::ReferenceMode,
                ),
                (!widget.advanced.bands().is_empty(), Field::BandCount),
            ] {
                if enabled {
                    self.issue(location, at(ErrorCode::Incompatible, field))?;
                }
            }
        }
        let display = widget.display;
        if !widget.gauge.valid_domain(widget.channel.domain()) {
            self.issue(location, at(ErrorCode::Bounds, Field::GaugeRange))?;
        }
        if display.decimals > 3 {
            self.issue(location, at(ErrorCode::Bounds, Field::Decimals))?;
        }
        if display.afr.enabled() && widget.channel != WidgetChannel::Lambda {
            self.issue(location, at(ErrorCode::Incompatible, Field::Afr))?;
        }
        let (low, high) = widget.channel.domain();
        if let GraphRange::Fixed { min, max } = display.graph_range
            && (!in_range(min, low, high) || !in_range(max, low, high) || min >= max)
        {
            self.issue(location, at(ErrorCode::Bounds, Field::GraphRange))?;
        }

        ControlFlow::Continue(())
    }

    /// Checks canonical limits, timing and ordered bands of `widget` at `location`. Returns early if the callback
    /// breaks.
    ///
    /// An invalid band minimum leaves a valid upper endpoint unblamed in
    /// [`invalid_band_minimum_never_blames_a_valid_maximum_and_keeps_later_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    fn advanced(
        &mut self,
        widget: &Widget,
        location: ValidationLocation,
    ) -> ControlFlow<()> {
        let at = |code, field| ValidationError::widget(widget, code, field);
        let (low, high) = widget.channel.domain();
        let advanced = &widget.advanced;
        if widget.channel.scalar().is_some() && advanced.ignition_warning != IgnitionWarningPresentation::Global {
            self.issue(
                location,
                at(ErrorCode::Incompatible, Field::IgnitionWarningPresentation),
            )?;
        }
        if !advanced.readout.compatible_widget(widget.channel) {
            self.issue(location, at(ErrorCode::Incompatible, Field::Readout))?;
        }
        if widget.display.afr.enabled() != advanced.readout.includes_afr() {
            self.issue(location, at(ErrorCode::Incompatible, Field::Afr))?;
        }
        if widget.channel != WidgetChannel::Boost && advanced.secondary != Secondary::None {
            self.issue(location, at(ErrorCode::Incompatible, Field::Secondary))?;
        }
        if advanced.smoothing_ms != 0 && !(50..=5_000).contains(&advanced.smoothing_ms) {
            self.issue(location, at(ErrorCode::Bounds, Field::Smoothing))?;
        }
        if !(100..=60_000).contains(&advanced.peak_hold_ms) {
            self.issue(location, at(ErrorCode::Bounds, Field::PeakHold))?;
        }
        if !advanced.reference.is_finite()
            || ((advanced.reference_mode == ReferenceMode::Manual || widget.channel.scalar().is_none())
                && !in_range(advanced.reference, low, high))
        {
            self.issue(location, at(ErrorCode::Bounds, Field::Reference))?;
        }
        let mut previous_max = None;
        for (index, band) in (0_u8..).zip(advanced.bands()) {
            if !in_range(band.min, low, high) {
                self.issue(location, at(ErrorCode::Bounds, Field::BandMinimum(index)))?;
            }
            if !in_range(band.max, low, high) || (in_range(band.min, low, high) && band.min >= band.max) {
                self.issue(location, at(ErrorCode::Bounds, Field::BandMaximum(index)))?;
            }
            if in_range(band.min, low, high)
                && previous_max.is_some_and(|prior| in_range(prior, low, high) && prior > band.min)
            {
                self.issue(location, at(ErrorCode::Overlap, Field::BandOrder(index)))?;
            }
            previous_max = Some(band.max);
            if !band.color.contrasts(widget.colors.track) {
                self.issue(location, at(ErrorCode::Contrast, Field::BandColor(index)))?;
            }
        }

        ControlFlow::Continue(())
    }

    /// Checks `widget` thresholds at `location` and acknowledgment routes in `config`. Returns early if the callback
    /// breaks.
    ///
    /// Disabled rules retain their threshold and timing checks in
    /// [`thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    fn warning(
        &mut self,
        config: &Config,
        widget: &Widget,
        location: ValidationLocation,
    ) -> ControlFlow<()> {
        let at = |code, field| ValidationError::widget(widget, code, field);
        let warning = &widget.warning;
        if widget.channel.scalar().is_none() {
            if warning.mode != LimitMode::Low {
                self.issue(location, at(ErrorCode::Incompatible, Field::WarningMode))?;
            }
            if warning.applicability != Applicability::DemoOnly {
                self.issue(location, at(ErrorCode::Incompatible, Field::WarningApplicability))?;
            }
            if warning.min_load_percent != 0.0 {
                self.issue(location, at(ErrorCode::Incompatible, Field::WarningLoad))?;
            }
        }
        let extra = warning.advanced;
        if extra.snooze_s != 0 && !(5..=900).contains(&extra.snooze_s) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningSnooze))?;
        }
        if warning.enabled
            && (extra.latch || extra.snooze_s != 0)
            && !config
                .controls
                .screens
                .get(ControlPage::Dashboard.index())
                .is_some_and(|screen| {
                    screen
                        .buttons
                        .iter()
                        .any(|button| [button.tap, button.hold].contains(&ControlAction::AcknowledgeWarnings))
                })
        {
            self.issue(location, at(ErrorCode::Reference, Field::WarningAcknowledge))?;
        }
        self.thresholds(widget, location)?;
        if !in_range(warning.min_load_percent, 0.0, 100.0) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningLoad))?;
        }
        if !(1..=30_000).contains(&warning.on_ms) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningOn))?;
        }
        if !(1..=30_000).contains(&warning.off_ms) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningOff))?;
        }
        if !text_valid(&warning.message, MAX_WARNING_MESSAGE_BYTES) {
            self.issue(location, at(ErrorCode::Text, Field::WarningMessage))?;
        }

        ControlFlow::Continue(())
    }

    /// Checks `widget` threshold domains and hysteresis at `location`. Returns early on cancellation.
    ///
    /// Disabled rules retain their threshold and timing checks in
    /// [`thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    fn thresholds(
        &mut self,
        widget: &Widget,
        location: ValidationLocation,
    ) -> ControlFlow<()> {
        let at = |code, field| ValidationError::widget(widget, code, field);
        let (low, high) = widget.channel.domain();
        let warning = &widget.warning;
        let extra = warning.advanced;
        let window = matches!(warning.mode, LimitMode::OutsideWindow | LimitMode::InsideWindow);
        if if window {
            !in_range(extra.trigger_high, low, high)
        } else {
            extra.trigger_high.to_bits() != 0
        } {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningTriggerHigh))?;
        }
        if if window {
            !in_range(extra.clear_high, low, high)
        } else {
            extra.clear_high.to_bits() != 0
        } {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningClearHigh))?;
        }
        if (widget.channel == WidgetChannel::Lambda) != (warning.mode == LimitMode::LambdaDeviation) {
            self.issue(location, at(ErrorCode::Incompatible, Field::WarningMode))?;
        }
        let (lower_limit, upper_limit) = if warning.mode == LimitMode::LambdaDeviation {
            (0.0, 2.0)
        } else if widget.channel.scalar().is_none() {
            (low, 0.0)
        } else {
            (low, high)
        };
        if !in_range(warning.trigger, lower_limit, upper_limit) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningTrigger))?;
        }
        if !in_range(warning.clear, lower_limit, upper_limit) {
            self.issue(location, at(ErrorCode::Bounds, Field::WarningClear))?;
        }
        let bounds_valid = in_range(warning.trigger, lower_limit, upper_limit)
            && in_range(warning.clear, lower_limit, upper_limit)
            && (!window
                || (in_range(extra.trigger_high, lower_limit, upper_limit)
                    && in_range(extra.clear_high, lower_limit, upper_limit)));
        if bounds_valid && !thresholds_ordered(warning, widget.channel.scalar().is_none()) {
            self.issue(location, at(ErrorCode::Hysteresis, Field::WarningClear))?;
        }
        ControlFlow::Continue(())
    }

    /// Checks global warning appearance and source metadata in `config`. Returns early if the callback breaks.
    ///
    /// A mismatched source does not hide route and timing failures in
    /// [`incompatible_source_skips_dependent_metadata_but_collects_route_and_freshness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/collect_validation.rs).
    fn sources(
        &mut self,
        config: &Config,
    ) -> ControlFlow<()> {
        let error = ValidationError::new;
        let mut location = ValidationLocation::root(Field::WarningPage);
        if !(500..=10_000).contains(&config.warnings.page_ms) {
            self.issue(location, error(ErrorCode::Bounds, Field::WarningPage))?;
        }
        if !config
            .warning_colors
            .foreground
            .contrasts(config.warning_colors.background)
        {
            self.issue(location, error(ErrorCode::Contrast, Field::WarningColors))?;
        }
        for (channel, source) in Channel::ALL.into_iter().zip(&config.sources) {
            location = ValidationLocation {
                channel: Some(channel),
                ..ValidationLocation::root(Field::Version)
            };

            let at = |code, field| {
                ValidationError {
                    channel: Some(channel),
                    ..error(code, field)
                }
            };
            let def = definition(source.definition);
            let compatible = def.channel.is_none_or(|owner| owner == channel);
            if !compatible {
                self.issue(location, at(ErrorCode::Incompatible, Field::SourceDefinition))?;
            }
            if compatible && source.access != def.access {
                self.issue(location, at(ErrorCode::SourceMetadata, Field::SourceAccess))?;
            }
            if compatible && source.decoder != def.decoder {
                self.issue(location, at(ErrorCode::SourceMetadata, Field::SourceDecoder))?;
            }
            if compatible && source.evidence != def.evidence {
                self.issue(location, at(ErrorCode::SourceMetadata, Field::SourceEvidence))?;
            }
            if let Route::Physical11 { request, response } = source.route
                && (request > 0x7FF || response > 0x7FF || request == response || request == 0x7DF)
            {
                self.issue(location, at(ErrorCode::Bounds, Field::SourceRoute))?;
            }
            if let Poll::EveryMs(period) = source.poll
                && (source.definition == DefinitionId::Disabled
                    || !(minimum_period(channel)..=10_000).contains(&period))
            {
                self.issue(location, at(ErrorCode::Bounds, Field::SourcePoll))?;
            }
            if !(1..=channel.freshness_cap()).contains(&source.freshness_ms) {
                self.issue(location, at(ErrorCode::Bounds, Field::SourceFreshness))?;
            }
        }

        ControlFlow::Continue(())
    }
}
/// Returns whether `warning` has the required hysteresis. Only `ignition` permits equal low thresholds.
///
/// Disabled rules retain their threshold and timing checks in
/// [`thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
fn thresholds_ordered(
    warning: &WarningSettings,
    ignition: bool,
) -> bool {
    let trigger = warning.trigger;
    let clear = warning.clear;
    let clear_high = warning.advanced.clear_high;
    let trigger_high = warning.advanced.trigger_high;
    match warning.mode {
        LimitMode::High | LimitMode::LambdaDeviation => clear < trigger,
        LimitMode::Low => {
            if ignition {
                clear >= trigger
            } else {
                clear > trigger
            }
        }
        LimitMode::OutsideWindow => trigger < clear && clear <= clear_high && clear_high < trigger_high,
        LimitMode::InsideWindow => clear < trigger && trigger <= trigger_high && trigger_high < clear_high,
    }
}

#[cfg(test)]
/// Visitor-order and identity-exhaustion regressions for otherwise valid configurations.
mod cache_tests {
    use super::{
        CacheIdentityStatus,
        ConfigCacheIdentity,
        ControlFlow,
        Field,
        ValidatedConfig,
        validate,
        visit_validation,
    };
    use crate::default_config;
    #[test]
    /// First-error visitor and borrowed admission stop at the same malformed placement.
    ///
    /// # Panics
    /// Panics if the fixture lacks two widgets or admission disagrees about error order.
    fn visitor_first_error_matches_borrowed_validator() {
        let mut config = default_config();
        assert!(
            config.widgets.len() >= 2,
            "the default must contain two independent candidates"
        );
        let mut widgets = config.widgets.iter_mut();
        if let (Some(first_widget), Some(second_widget)) = (widgets.next(), widgets.next()) {
            first_widget.placement.row = 255;
            second_widget.label.clear();
        }
        let mut first = None;
        let result = visit_validation(&config, |issue| {
            first = Some(issue.error);
            ControlFlow::Break(())
        });
        assert_eq!(result, ControlFlow::Break(()));
        assert_eq!(first, ValidatedConfig::validate_ref(&config).err());
        assert_eq!(first.map(|error| error.field), Some(Field::Placement));
    }
    #[test]
    /// Exhaustion disables exact caching without changing valid model semantics or clone state.
    ///
    /// # Panics
    /// Panics if the default is invalid or exhausting the issuer changes admitted settings.
    fn actual_issuance_failure_preserves_validation_and_semantic_equality() {
        let [last, exhausted] = ConfigCacheIdentity::terminal_issuance();
        let result = validate(default_config()).map(|mut config| {
            let original = config.clone();
            config.publish_issued(last);
            assert_eq!(config.cache_identity_status(), CacheIdentityStatus::Tracked);
            config.publish_issued(exhausted);
            assert_eq!(config.cache_identity_status(), CacheIdentityStatus::Exhausted);
            assert_eq!(config.cache_identity(), None);
            assert_eq!(config.clone().cache_identity_status(), CacheIdentityStatus::Exhausted);
            assert_eq!(config, original);
        });
        assert_eq!(result, Ok(()), "reviewed defaults must validate");
    }
}
