//! Complete configuration and widget defaults.
//! Warning examples are synthetic-only; source catalogue selections do not qualify vehicle traffic.
use crate::{
    AdvancedDisplay,
    AdvancedWarning,
    Applicability,
    Channel,
    Config,
    DisplayOptions,
    Gauge,
    GaugeKind,
    GraphRange,
    LimitMode,
    Placement,
    WarningSettings,
    Widget,
    WidgetChannel,
    WidgetColors,
};

/// Return a default widget for `channel`, retaining caller-supplied `id`, `view` and `placement`.
///
/// Caller geometry/IDs are not validated here. Warnings are reviewed synthetic examples,
/// not recommended engine limits; boost warning defaults off. Built-in ASCII lengths are asserted.
///
/// # Panics
/// Panics only if the reviewed built-in data outgrow their fixed model capacities.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Placement, Span, default_widget};
/// let placement = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// let widget = default_widget(Channel::Boost, 12, 3, placement);
/// assert_eq!(
///     (widget.id, widget.view),
///     (12, 3),
///     "caller identity survives"
/// );
/// assert_eq!(widget.placement, placement, "geometry is preserved");
/// ```
#[inline]
#[must_use = "place the returned scalar tile in the selected view"]
pub fn default_widget(
    channel: Channel,
    id: u16,
    view: u8,
    placement: Placement,
) -> Widget {
    let (mode, trigger, clear) = match channel {
        Channel::Water => (LimitMode::High, 110.0, 105.0),
        Channel::Oil => (LimitMode::High, 130.0, 125.0),
        Channel::Dsg => (LimitMode::High, 120.0, 115.0),
        Channel::Iat => (LimitMode::High, 60.0, 55.0),
        Channel::Egt => (LimitMode::High, 1050.0, 1000.0),
        Channel::Battery => (LimitMode::Low, 11.5, 12.0),
        Channel::Lambda => (LimitMode::LambdaDeviation, 0.15, 0.05),
        Channel::Boost => (LimitMode::High, 2.5, 2.3),
    };
    Widget {
        id,
        view,
        channel: channel.into(),
        placement,
        label: Config::built_in(channel.label()),
        gauge: Gauge::for_channel(channel),
        colors: WidgetColors::default(),
        advanced: AdvancedDisplay::for_channel(channel, channel == Channel::Lambda),
        display: DisplayOptions {
            decimals: match channel {
                Channel::Boost => 2,
                Channel::Battery => 1,
                Channel::Lambda => 3,
                Channel::Water | Channel::Oil | Channel::Dsg | Channel::Iat | Channel::Egt => 0,
            },
            graph: channel != Channel::Boost,
            average: !matches!(channel, Channel::Boost | Channel::Lambda | Channel::Battery),
            extrema: channel != Channel::Lambda,
            trend: (!matches!(channel, Channel::Boost | Channel::Lambda)).into(),
            afr: (channel == Channel::Lambda).into(),
            graph_range: GraphRange::Auto,
        },
        warning: WarningSettings {
            enabled: channel != Channel::Boost,
            applicability: Applicability::DemoOnly,
            mode,
            trigger,
            clear,
            min_load_percent: 60.0,
            on_ms: 1000,
            off_ms: 500,
            message: Config::built_in(channel.label()),
            advanced: AdvancedWarning::DEFAULT,
        },
    }
}

/// Return the complete one-view, eight-cell landscape default with disabled BLE.
/// Defaults are editable candidates; callers seeking runtime proof must still validate them.
///
/// # Panics
/// Panics only if the reviewed built-in data outgrow their fixed model capacities.
///
/// # Examples
///
/// ```
/// use dashboard_config::default_config;
/// let config = default_config();
/// assert_eq!(config.widgets.len(), 8, "one full landscape grid");
/// assert!(!config.ble.enabled, "radio use is opt-in");
/// ```
#[inline]
#[must_use = "retain the editable draft for validation"]
pub fn default_config() -> Config {
    let mut config = Config::empty_config();
    config.fill_default_config();
    config
}

/// Return the group widget with caller `id`, `view` and `placement`, without validating their geometry.
///
/// Defaults show simultaneous status/number at one decimal and a global `DemoOnly` ignition warning.
/// Shared trigger/clear zero means strictly negative degrees trigger and zero clears after dwell.
/// Dormant degree bounds are representation limits, not recommended engine limits.
///
/// # Panics
/// Panics only if the reviewed built-in data outgrow their fixed model capacities.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Placement, Span, default_ignition_widget};
/// let placement = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// let widget = default_ignition_widget(12, 3, placement);
/// assert_eq!(
///     (widget.id, widget.view),
///     (12, 3),
///     "caller identity survives"
/// );
/// assert_eq!(widget.placement, placement, "geometry is preserved");
/// ```
#[inline]
#[must_use = "place the returned group tile in the selected view"]
pub fn default_ignition_widget(
    id: u16,
    view: u8,
    placement: Placement,
) -> Widget {
    Widget {
        id,
        view,
        channel: WidgetChannel::IgnitionRetard,
        placement,
        label: Config::built_in("IGN RETARD"),
        display: DisplayOptions {
            decimals: 1,
            graph: false,
            average: false,
            extrema: false,
            trend: false.into(),
            afr: false.into(),
            graph_range: GraphRange::Auto,
        },
        warning: WarningSettings {
            enabled: true,
            applicability: Applicability::DemoOnly,
            mode: LimitMode::Low,
            trigger: 0.0,
            clear: 0.0,
            min_load_percent: 0.0,
            on_ms: 1000,
            off_ms: 500,
            message: Config::built_in("Ignition retarded"),
            advanced: AdvancedWarning::DEFAULT,
        },
        gauge: Gauge {
            kind: GaugeKind::Numeric,
            min: -327.68,
            max: 327.67,
            expand: false,
        },
        colors: WidgetColors::default(),
        advanced: AdvancedDisplay::for_ignition(),
    }
}

/// Return scalar or group defaults for `channel`, preserving caller `id`, `view`
/// and `placement` without validating their identity or geometry.
///
/// # Panics
/// Panics only if the reviewed built-in data outgrow their fixed model capacities.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Placement, Span, WidgetChannel, default_widget_for_channel};
/// let placement = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// let widget = default_widget_for_channel(WidgetChannel::Oil, 12, 3, placement);
/// assert_eq!(
///     (widget.id, widget.view),
///     (12, 3),
///     "caller identity survives"
/// );
/// assert_eq!(widget.placement, placement, "geometry is preserved");
/// ```
#[inline]
#[must_use = "store the returned tile before editing"]
pub fn default_widget_for_channel(
    channel: WidgetChannel,
    id: u16,
    view: u8,
    placement: Placement,
) -> Widget {
    channel.scalar().map_or_else(
        || default_ignition_widget(id, view, placement),
        |scalar| default_widget(scalar, id, view, placement),
    )
}
