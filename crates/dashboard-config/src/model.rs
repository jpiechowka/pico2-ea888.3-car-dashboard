//! Portable bounded model. Serde enforces shape/capacity; [`crate::validate()`] admits semantics.
//! Numeric display limits and documentary decoder selections do not qualify vehicle requests.
use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

use crate::{
    BleSettings,
    ButtonBinding,
    Color,
    ControlAction,
    ControlMap,
    GaugeDecoration,
    LedSettings,
    Orientation,
    RotationAction,
    ScreenBindings,
    WarningColors,
    WidgetCapabilities,
    default_widget,
    definition,
};

/// Current dashboard payload schema; older supported versions migrate before admission.
pub const VERSION: u16 = 7;
/// Fixed documentary source-catalogue revision expected by validation.
pub const CATALOGUE_VERSION: u16 = 1;
/// Maximum named views retained in one configuration.
pub const MAX_VIEWS: usize = 8;
/// Maximum widget instances across all views, not per view.
pub const MAX_WIDGETS: usize = 64;
/// Maximum stored view-name UTF-8 bytes; admission additionally requires nonblank printable ASCII.
pub const MAX_VIEW_NAME_BYTES: usize = 14;
/// Maximum stored widget-label UTF-8 bytes; admission further limits text by the widget span.
pub const MAX_WIDGET_LABEL_BYTES: usize = 24;
/// Maximum stored warning-message UTF-8 bytes; admission additionally requires nonblank printable ASCII.
pub const MAX_WARNING_MESSAGE_BYTES: usize = 20;
/// Maximum accepted dashboard binary file bytes, including its envelope.
pub const MAX_FILE_BYTES: usize = 16 * 1024;
/// Maximum accepted JSON source bytes before bounded deserialization.
pub const MAX_JSON_BYTES: usize = 128 * 1024;

/// Editable candidate; fields may be invalid until wrapped by [`crate::ValidatedConfig`].
/// Collections are bounded; strings hold UTF-8 bytes, with printable-ASCII rules at validation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{CATALOGUE_VERSION, Config, VERSION, default_config};
/// let draft: Config = default_config();
/// assert_eq!(draft.version, VERSION, "current payload version");
/// assert_eq!(
///     draft.catalogue_version, CATALOGUE_VERSION,
///     "matching source catalogue"
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Payload schema, equal to [`VERSION`] after migration.
    pub version: u16,
    /// Documentary catalogue version, equal to [`CATALOGUE_VERSION`].
    pub catalogue_version: u16,
    /// Nonzero ID of a retained view, independent of its array position.
    pub boot_view: u8,
    /// One to eight uniquely identified views in navigation order.
    pub views: Vec<View, MAX_VIEWS>,
    /// Zero to sixty-four instances; admission rejects overlap within each view.
    pub widgets: Vec<Widget, MAX_WIDGETS>,
    /// Source selection indexed by [`Channel::index`]; does not authorize traffic.
    pub sources: [ChannelSource; 8],
    /// Dashboard warning selection and page timing.
    pub warnings: WarningPresentation,
    /// Explicit stoichiometric assumption used only for lambda-to-AFR conversion.
    pub fuel: Fuel,
    /// Shared popup foreground/background with validated contrast.
    pub warning_colors: WarningColors,
    /// Screen-specific input routes with a reserved Y recovery hold.
    pub controls: ControlMap,
    /// Per-channel history duration, 10..=900 seconds, indexed by channel.
    pub history_seconds: [u16; 8],
    /// Reduce decorative animation; does not change sensor freshness or warning thresholds.
    pub reduced_motion: bool,
    /// Dashboard RGB policy; independent of standalone BLE-probe status colors.
    pub led: LedSettings,
    /// Default mounting inherited by views without an override and by diagnostic screens.
    pub orientation: Orientation,
    /// Optional adapter selection and bounded transport timeouts; contains no bond secrets.
    pub ble: BleSettings,
}

/// Named view; widgets reference its ID rather than its position in [`Config::views`].
///
/// # Examples
///
/// ```
/// use dashboard_config::{View, default_config};
/// let draft = default_config();
/// let first: Option<&View> = draft.views.first();
/// assert_eq!(
///     first.map(|view| view.name.as_str()),
///     Some("Overview"),
///     "initial view"
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    /// Unique nonzero identifier within the configuration.
    pub id: u8,
    /// Nonblank printable ASCII, at most fourteen bytes after admission.
    pub name: String<MAX_VIEW_NAME_BYTES>,
    /// Mounting override; explicit JSON `null` inherits the device default.
    #[serde(deserialize_with = "Orientation::required_override")]
    pub orientation: Option<Orientation>,
}

impl Config {
    /// Returns a copy of the reviewed static `text` with byte capacity `N`.
    ///
    /// # Panics
    /// A built-in label that outgrows its field is a source contract violation.
    ///
    /// The overview retains eight fixed cells in
    /// [`reviewed_default_has_one_overview_and_eight_fixed_channel_cells`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    pub(super) fn built_in<const N: usize>(text: &'static str) -> String<N> {
        let mut value = String::new();
        let result = value.push_str(text);
        assert!(result.is_ok(), "built-in {text:?} exceeds {N} bytes: {result:?}");
        value
    }

    /// Return legally initialized storage only, not an admitted document or public default.
    /// Private slots must replace and validate all placeholders before publication.
    ///
    /// The overview retains eight fixed cells in
    /// [`reviewed_default_has_one_overview_and_eight_fixed_channel_cells`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    pub(super) const fn empty_config() -> Self {
        Self {
            version: 0,
            catalogue_version: 0,
            boot_view: 0,
            views: Vec::new(),
            widgets: Vec::new(),
            sources: [ChannelSource {
                definition: DefinitionId::Disabled,
                access: Access::None,
                decoder: Decoder::None,
                evidence: Evidence::Disabled,
                route: Route::Unknown,
                poll: Poll::Off,
                freshness_ms: 0,
            }; 8],
            warnings: WarningPresentation {
                scope: WarningScope::AllViews,
                mode: WarningMode::CycleOne,
                page_ms: 0,
            },
            fuel: Fuel::EquivalentGasoline,
            warning_colors: WarningColors {
                foreground: Color(0),
                background: Color(0),
            },
            history_seconds: [120; 8],
            reduced_motion: false,
            led: LedSettings::DEFAULT,
            orientation: Orientation::Landscape,
            ble: BleSettings::DEFAULT,
            controls: ControlMap {
                hold_ms: 0,
                screens: [ScreenBindings {
                    buttons: [ButtonBinding {
                        tap: ControlAction::None,
                        hold: ControlAction::None,
                    }; 4],
                    encoder_rotation: RotationAction::None,
                    encoder_click: ControlAction::None,
                }; 3],
            },
        }
    }

    /// Replace every field in `self` in place with complete defaults, clearing old collections.
    ///
    /// Avoids a second full-size model temporary. Panics only on impossible reviewed built-in
    /// string/capacity drift; no previous candidate field survives a successful fill.
    ///
    /// # Panics
    /// Panics only if the reviewed built-in data outgrow their fixed model capacities.
    ///
    /// The overview retains eight fixed cells in
    /// [`reviewed_default_has_one_overview_and_eight_fixed_channel_cells`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    pub(super) fn fill_default_config(&mut self) {
        self.ble = BleSettings::DEFAULT;
        self.version = VERSION;
        self.catalogue_version = CATALOGUE_VERSION;
        self.boot_view = 1;
        self.views.clear();
        assert_eq!(
            self.views
                .push(View {
                    id: 1,
                    name: Self::built_in("Overview"),
                    orientation: None,
                })
                .map_err(|view| view.id),
            Ok(()),
            "the overview must fit in an empty view list"
        );
        self.widgets.clear();
        // The reviewed placement table fixes IDs independently of catalogue order.
        for (id, channel, column, row) in [
            (1, Channel::Boost, 0, 0),
            (2, Channel::Lambda, 1, 0),
            (3, Channel::Battery, 2, 0),
            (4, Channel::Water, 3, 0),
            (5, Channel::Oil, 0, 1),
            (6, Channel::Dsg, 1, 1),
            (7, Channel::Iat, 2, 1),
            (8, Channel::Egt, 3, 1),
        ] {
            let widget = default_widget(
                channel,
                id,
                1,
                Placement {
                    column,
                    row,
                    span: Span::OneByOne,
                },
            );
            assert_eq!(
                self.widgets.push(widget).map_err(|rejected| rejected.id),
                Ok(()),
                "the eight default widgets must fit in an empty widget list"
            );
        }
        let ids = [
            DefinitionId::ObdMapMinusAmbient,
            DefinitionId::ObdOil5c,
            DefinitionId::ObdCoolant05,
            DefinitionId::DsgOil2104,
            DefinitionId::ObdIntake0f,
            DefinitionId::UnresolvedEgt,
            DefinitionId::ObdVoltage42,
            DefinitionId::SimosLambda10c0,
        ];
        for ((source, channel), id) in self.sources.iter_mut().zip(Channel::ALL).zip(ids) {
            *source = definition(id).source(channel);
        }
        self.warnings = WarningPresentation {
            scope: WarningScope::AllViews,
            mode: WarningMode::CycleOne,
            page_ms: 2000,
        };
        self.fuel = Fuel::EquivalentGasoline;
        self.warning_colors = WarningColors::default();
        self.controls = ControlMap::default();
        self.history_seconds = [120; 8];
        self.reduced_motion = false;
        self.led = LedSettings::DEFAULT;
        self.orientation = Orientation::Landscape;
    }

    /// Return effective mounting for the first view matching `id`, or `None` if absent.
    /// No validation occurs here; admission separately rejects duplicate IDs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Orientation, default_config};
    /// let mut draft: dashboard_config::Config = default_config();
    /// draft.orientation = Orientation::Portrait;
    /// assert_eq!(
    ///     dashboard_config::Config::view_orientation(&draft, 1),
    ///     Some(Orientation::Portrait),
    ///     "inherited mounting"
    /// );
    /// assert_eq!(
    ///     dashboard_config::Config::view_orientation(&draft, 0),
    ///     None,
    ///     "unknown view"
    /// );
    /// ```
    #[inline]
    #[must_use = "handle an unknown view before selecting geometry"]
    pub fn view_orientation(
        &self,
        id: u8,
    ) -> Option<Orientation> {
        self.views
            .iter()
            .find(|view| view.id == id)
            .map(|view| view.orientation.unwrap_or(self.orientation))
    }
}

/// One scalar or four-cylinder presentation and optional shared warning rule, placed within its referenced view.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Widget, WidgetChannel, default_config};
/// let draft = default_config();
/// let first: Option<&Widget> = draft.widgets.first();
/// assert_eq!(
///     first.map(|widget| widget.channel),
///     Some(WidgetChannel::Boost),
///     "first dashboard tile"
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Widget {
    /// Unique nonzero identifier across every view.
    pub id: u16,
    /// Existing view ID; not an array index.
    pub view: u8,
    /// Presentation selector; group widgets have no scalar source/history index.
    pub channel: WidgetChannel,
    /// Logical cell position and span; 2×1 remains horizontal in portrait.
    pub placement: Placement,
    /// Printable nonblank label; admission allows twelve bytes per spanned column.
    pub label: String<MAX_WIDGET_LABEL_BYTES>,
    /// Numeric precision and optional graph/statistic visibility.
    pub display: DisplayOptions,
    /// Raw-sample warning rule, independent of presentation smoothing.
    pub warning: WarningSettings,
    /// Gauge shape and canonical range; not an engine operating-limit recommendation.
    pub gauge: crate::Gauge,
    /// Per-role RGB565 colors with required pairwise contrast.
    pub colors: crate::WidgetColors,
    /// Readout units, timing, peak/reference and bounded gauge-band presentation.
    pub advanced: crate::AdvancedDisplay,
}

impl Widget {
    /// Return selector/style/span capabilities; group widgets expose no scalar decorations.
    /// Does not mutate or discard dormant option values.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// assert!(tile.capabilities().history, "numeric tiles support history");
    /// ```
    #[inline]
    #[must_use = "check layout support before drawing decorations"]
    pub fn capabilities(&self) -> WidgetCapabilities {
        if self.channel.scalar().is_none() {
            return WidgetCapabilities {
                secondary: false,
                history: false,
                gauge: GaugeDecoration::None,
                statistics: false,
            };
        }
        let numeric = self.gauge.kind.is_numeric();
        WidgetCapabilities {
            secondary: numeric || self.placement.span != Span::OneByOne,
            history: numeric,
            gauge: if numeric {
                GaugeDecoration::None
            } else if self.placement.span == Span::TwoByTwo {
                GaugeDecoration::Labeled
            } else {
                GaugeDecoration::Compact
            },
            statistics: numeric || self.placement.span == Span::TwoByTwo,
        }
    }

    /// Return whether the style/span has room for statistics, regardless of enabled options.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// assert!(tile.supports_statistics(), "statistics fit a numeric tile");
    /// ```
    #[inline]
    #[must_use = "layout support differs from the stored selection"]
    pub fn supports_statistics(&self) -> bool { self.capabilities().statistics }

    /// Return whether graph is enabled and the current layout supports history.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let mut tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// tile.display.graph = false;
    /// assert!(
    ///     !dashboard_config::Widget::shows_graph(&tile),
    ///     "disabled history"
    /// );
    /// ```
    #[inline]
    #[must_use = "check trace visibility before drawing history"]
    pub fn shows_graph(&self) -> bool { self.capabilities().history && self.display.graph }

    /// Return whether trend is enabled for a scalar numeric layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let mut tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// tile.display.trend = false.into();
    /// assert!(
    ///     !dashboard_config::Widget::shows_trend(&tile),
    ///     "trend hidden by choice"
    /// );
    /// ```
    #[inline]
    #[must_use = "check trend visibility before drawing its arrow"]
    pub fn shows_trend(&self) -> bool { self.capabilities().history && self.display.trend.enabled() }

    /// Return whether average is enabled in a statistics-capable layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// assert!(tile.shows_average(), "oil average is available by default");
    /// ```
    #[inline]
    #[must_use = "check average visibility before formatting statistics"]
    pub fn shows_average(&self) -> bool { self.supports_statistics() && self.display.average }

    /// Return whether extrema are enabled in a statistics-capable layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let mut tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// tile.display.extrema = false;
    /// assert!(
    ///     !dashboard_config::Widget::shows_extrema(&tile),
    ///     "hide both limits"
    /// );
    /// ```
    #[inline]
    #[must_use = "check extrema visibility before drawing limits"]
    pub fn shows_extrema(&self) -> bool { self.supports_statistics() && self.display.extrema }
}

/// Stable eight-channel order shared by arrays, source selection and runtime models.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, DefinitionId, default_config};
/// let draft = default_config();
/// let source = draft.sources.get(Channel::Water.index());
/// assert_eq!(
///     source.map(|entry| entry.definition),
///     Some(DefinitionId::ObdCoolant05),
///     "coolant metadata"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Channel {
    /// Relative pressure in canonical bar; requires qualified MAP and ambient inputs.
    Boost,
    /// Engine oil temperature in canonical degrees Celsius.
    Oil,
    /// Engine coolant temperature in canonical degrees Celsius.
    Water,
    /// Transmission oil temperature in canonical degrees Celsius; source remains qualification-dependent.
    Dsg,
    /// Intake-air temperature in canonical degrees Celsius.
    Iat,
    /// Measured exhaust-gas temperature in canonical degrees Celsius; unresolved sources stay unavailable.
    Egt,
    /// ECU module supply voltage in volts, not necessarily a battery-post measurement.
    Battery,
    /// Dimensionless actual lambda; AFR requires an explicit fuel assumption.
    Lambda,
}

impl Channel {
    /// Complete stable array/index order; changing it changes serialized channel-array meaning.
    pub const ALL: [Self; 8] = [
        Self::Boost,
        Self::Oil,
        Self::Water,
        Self::Dsg,
        Self::Iat,
        Self::Egt,
        Self::Battery,
        Self::Lambda,
    ];

    /// Return the zero-based index into eight-element channel arrays.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// assert_eq!(Channel::Oil.index(), 1, "oil follows boost");
    /// for (index, channel) in Channel::ALL.into_iter().enumerate() {
    ///     assert_eq!(
    ///         channel.index(),
    ///         index,
    ///         "channel arrays follow catalogue order"
    ///     );
    /// }
    /// ```
    #[inline]
    #[must_use = "use the position in channel-ordered tables"]
    pub const fn index(self) -> usize {
        match self {
            Self::Boost => 0,
            Self::Oil => 1,
            Self::Water => 2,
            Self::Dsg => 3,
            Self::Iat => 4,
            Self::Egt => 5,
            Self::Battery => 6,
            Self::Lambda => 7,
        }
    }

    /// Return the default short ASCII label; custom widget labels are independent.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// assert_eq!(Channel::Battery.label(), "ECU V", "module voltage label");
    /// ```
    #[inline]
    #[must_use = "use the default label when constructing the tile"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Boost => "BOOST REL",
            Self::Oil => "OIL",
            Self::Water => "COOL",
            Self::Dsg => "DSG OIL",
            Self::Iat => "IAT",
            Self::Egt => "EGT",
            Self::Battery => "ECU V",
            Self::Lambda => "LAMBDA",
        }
    }

    /// Return maximum admitted freshness in milliseconds, not a polling guarantee.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// assert_eq!(
    ///     Channel::Boost.freshness_cap(),
    ///     500,
    ///     "boost has a half-second cap"
    /// );
    /// assert_eq!(
    ///     Channel::Battery.freshness_cap(),
    ///     2_000,
    ///     "module voltage has a two-second cap"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the sample age limit for this channel"]
    pub const fn freshness_cap(self) -> u16 {
        match self {
            Self::Boost | Self::Lambda => 500,
            Self::Battery => 2_000,
            Self::Oil | Self::Water | Self::Dsg | Self::Iat | Self::Egt => 3_000,
        }
    }

    /// Return inclusive editor bounds in canonical bar, volts, lambda or degrees Celsius.
    /// These are admission domains, not recommended engine operating limits.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// let (minimum, maximum) = Channel::Boost.domain();
    /// assert!(
    ///     minimum < 0.0 && maximum > 0.0,
    ///     "relative pressure includes vacuum"
    /// );
    /// ```
    #[inline]
    #[must_use = "check values against the canonical channel limits"]
    pub const fn domain(self) -> (f32, f32) {
        match self {
            Self::Boost => (-1.0, 10.0),
            Self::Battery => (0.0, 65.535),
            Self::Lambda => (0.01, 10.0),
            Self::Oil | Self::Water | Self::Dsg | Self::Iat | Self::Egt => (-100.0, 2_000.0),
        }
    }
}

/// Stable flat widget selector; first eight wire variants retain the historical scalar order.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, WidgetChannel};
/// assert_eq!(
///     WidgetChannel::from(Channel::Battery).scalar(),
///     Some(Channel::Battery),
///     "scalar round trip"
/// );
/// assert_eq!(
///     WidgetChannel::ALL.last(),
///     Some(&WidgetChannel::IgnitionRetard),
///     "group follows scalar channels"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WidgetChannel {
    /// Relative boost in bar.
    Boost,
    /// Engine oil temperature in Celsius.
    Oil,
    /// Coolant temperature in Celsius.
    Water,
    /// Transmission oil temperature in Celsius.
    Dsg,
    /// Intake air temperature in Celsius.
    Iat,
    /// Exhaust gas temperature in Celsius.
    Egt,
    /// ECU supply voltage in volts.
    Battery,
    /// Dimensionless lambda.
    Lambda,
    /// Four independent signed cylinder corrections in degrees; no qualified vehicle producer.
    IgnitionRetard,
}
impl WidgetChannel {
    /// Complete widget library order; this is not the scalar source/history array order.
    pub const ALL: [Self; 9] = [
        Self::Boost,
        Self::Oil,
        Self::Water,
        Self::Dsg,
        Self::Iat,
        Self::Egt,
        Self::Battery,
        Self::Lambda,
        Self::IgnitionRetard,
    ];

    /// Return a scalar identity, or `None` for the four-cylinder group.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::WidgetChannel;
    /// assert_eq!(
    ///     WidgetChannel::IgnitionRetard.scalar(),
    ///     None,
    ///     "a group has no scalar source"
    /// );
    /// ```
    #[inline]
    #[must_use = "group widgets have no scalar binding"]
    pub const fn scalar(self) -> Option<Channel> {
        match self {
            Self::Boost => Some(Channel::Boost),
            Self::Oil => Some(Channel::Oil),
            Self::Water => Some(Channel::Water),
            Self::Dsg => Some(Channel::Dsg),
            Self::Iat => Some(Channel::Iat),
            Self::Egt => Some(Channel::Egt),
            Self::Battery => Some(Channel::Battery),
            Self::Lambda => Some(Channel::Lambda),
            Self::IgnitionRetard => None,
        }
    }

    /// Return the default short ASCII widget label, independent of custom text.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::WidgetChannel;
    /// assert_eq!(
    ///     WidgetChannel::IgnitionRetard.label(),
    ///     "IGN RETARD",
    ///     "all cylinders share one tile"
    /// );
    /// ```
    #[inline]
    #[must_use = "use this label when constructing the widget"]
    pub const fn label(self) -> &'static str {
        match self.scalar() {
            Some(channel) => channel.label(),
            None => "IGN RETARD",
        }
    }

    /// Return canonical representation bounds; signed degrees for the group, never safety limits.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::WidgetChannel;
    /// let (minimum, maximum) = WidgetChannel::IgnitionRetard.domain();
    /// assert!(
    ///     minimum < -327.0 && maximum > 327.0,
    ///     "signed centidegrees in both directions"
    /// );
    /// ```
    #[inline]
    #[must_use = "check values against the canonical widget limits"]
    pub const fn domain(self) -> (f32, f32) {
        match self.scalar() {
            Some(channel) => channel.domain(),
            None => (-327.68, 327.67),
        }
    }
}
impl From<Channel> for WidgetChannel {
    /// Return the widget selector preserving the exact scalar identity of `channel`.
    ///
    /// The overview retains eight fixed cells in
    /// [`reviewed_default_has_one_overview_and_eight_fixed_channel_cells`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
    #[inline]
    fn from(channel: Channel) -> Self {
        match channel {
            Channel::Boost => Self::Boost,
            Channel::Oil => Self::Oil,
            Channel::Water => Self::Water,
            Channel::Dsg => Self::Dsg,
            Channel::Iat => Self::Iat,
            Channel::Egt => Self::Egt,
            Channel::Battery => Self::Battery,
            Channel::Lambda => Self::Lambda,
        }
    }
}

/// Supported rectangular cell footprints; orientation never transposes a span.
///
/// # Examples
///
/// ```
/// use dashboard_config::Span;
/// let wide = Span::TwoByOne;
/// assert_eq!(
///     (wide.columns(), wide.rows()),
///     (2, 1),
///     "wide tiles stay horizontal"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Span {
    /// One column by one row.
    OneByOne,
    /// Two horizontal columns by one row.
    TwoByOne,
    /// Two columns by two rows.
    TwoByTwo,
}

impl Span {
    /// Return horizontal cell count, always one or two.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Span;
    /// assert_eq!(
    ///     Span::TwoByTwo.columns(),
    ///     2,
    ///     "large tiles occupy two columns"
    /// );
    /// ```
    #[inline]
    #[must_use = "include the horizontal span in placement checks"]
    pub const fn columns(self) -> u8 { if matches!(self, Self::OneByOne) { 1 } else { 2 } }

    /// Return vertical cell count, always one or two.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Span;
    /// assert_eq!(Span::TwoByOne.rows(), 1, "a wide tile occupies one row");
    /// ```
    #[inline]
    #[must_use = "include the vertical span in placement checks"]
    pub const fn rows(self) -> u8 { if matches!(self, Self::TwoByTwo) { 2 } else { 1 } }
}

/// Candidate logical grid rectangle; checked conversion prevents overflow/out-of-panel access.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Placement, Span};
/// let tile = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// assert_eq!(tile.occupied(), Some(1), "top-left bit");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    /// Zero-based left column, interpreted using the effective view geometry.
    pub column: u8,
    /// Zero-based top dashboard row, below the fixed header.
    pub row: u8,
    /// Horizontal/vertical cell extent.
    pub span: Span,
}

/// Logical pixel rectangle with an exclusive right and bottom edge.
///
/// # Examples
///
/// ```
/// use dashboard_config::{PixelRect, Placement, Span};
/// let tile = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// assert_eq!(
///     tile.rect(),
///     Some(PixelRect {
///         x: 0,
///         y: 26,
///         width: 80,
///         height: 107
///     }),
///     "header excluded"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    /// Left pixel coordinate.
    pub x: u16,
    /// Top pixel coordinate, including header offset for dashboard placements.
    pub y: u16,
    /// Horizontal pixel extent.
    pub width: u16,
    /// Vertical pixel extent; row rounding can make equally sized spans differ by one pixel.
    pub height: u16,
}

impl Placement {
    /// Return landscape pixel bounds or `None` for overflow/out-of-grid placement.
    /// Orientation-aware callers must use [`Self::rect_in`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Placement, Span};
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// assert_eq!(
    ///     tile.rect().map(|bounds| bounds.width),
    ///     Some(80),
    ///     "landscape cell width"
    /// );
    /// assert_eq!(
    ///     Placement { column: 4, ..tile }.rect(),
    ///     None,
    ///     "outside the grid"
    /// );
    /// ```
    #[inline]
    #[must_use = "invalid landscape placements have no rectangle"]
    pub fn rect(self) -> Option<PixelRect> { self.rect_in(crate::Geometry::Landscape) }

    /// Return pixel bounds within `geometry`, or `None` if addition overflows or any edge is outside.
    /// No overlap check occurs here; configuration validation handles inter-widget occupancy.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Geometry, Placement, Span};
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// assert_eq!(
    ///     tile.rect_in(Geometry::Portrait).map(|bounds| bounds.width),
    ///     Some(120),
    ///     "portrait cell width"
    /// );
    /// assert_eq!(
    ///     Placement { column: 2, ..tile }.rect_in(Geometry::Portrait),
    ///     None,
    ///     "no third column"
    /// );
    /// ```
    #[inline]
    #[must_use = "check the oriented rectangle before drawing"]
    pub fn rect_in(
        self,
        geometry: crate::Geometry,
    ) -> Option<PixelRect> {
        let x = geometry.column_edge(self.column)?;
        let y = geometry.row_edge(self.row)?;
        let right = geometry.column_edge(self.column.checked_add(self.span.columns())?)?;
        let bottom = geometry.row_edge(self.row.checked_add(self.span.rows())?)?;
        Some(PixelRect {
            x,
            y,
            width: right.checked_sub(x)?,
            height: bottom.checked_sub(y)?,
        })
    }

    /// Return a row-major landscape occupancy mask, or `None` for invalid placement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Placement, Span};
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// assert_eq!(
    ///     Placement {
    ///         span: Span::TwoByTwo,
    ///         ..tile
    ///     }
    ///     .occupied(),
    ///     Some(0x33),
    ///     "four row-major cells"
    /// );
    /// assert_eq!(
    ///     Placement::occupied(Placement { row: 2, ..tile }),
    ///     None,
    ///     "outside the grid"
    /// );
    /// ```
    #[inline]
    #[must_use = "check the landscape occupancy before placing this widget"]
    pub fn occupied(self) -> Option<u8> { self.occupied_in(crate::Geometry::Landscape) }

    /// Return row-major eight-cell mask in `geometry`, or `None` for invalid bounds.
    /// Bit zero is the top-left dashboard cell; validation precedes all shifts/additions.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Geometry, Placement, Span};
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// assert_eq!(
    ///     Placement {
    ///         span: Span::TwoByTwo,
    ///         ..tile
    ///     }
    ///     .occupied_in(Geometry::Portrait),
    ///     Some(0x0F),
    ///     "first two portrait rows"
    /// );
    /// assert_eq!(
    ///     Placement::occupied_in(
    ///         Placement {
    ///             row: u8::MAX,
    ///             ..tile
    ///         },
    ///         Geometry::Portrait
    ///     ),
    ///     None,
    ///     "overflow is rejected"
    /// );
    /// ```
    #[inline]
    #[must_use = "check occupancy in the selected orientation"]
    pub fn occupied_in(
        self,
        geometry: crate::Geometry,
    ) -> Option<u8> {
        let last_row = self.row.checked_add(self.span.rows())?;
        let last_column = self.column.checked_add(self.span.columns())?;
        if last_row > geometry.rows() || last_column > geometry.columns() {
            return None;
        }
        let mut cells = 0_u8;
        for row in self.row..last_row {
            for column in self.column..last_column {
                let index = row.checked_mul(geometry.columns())?.checked_add(column)?;
                cells |= 1_u8.checked_shl(u32::from(index))?;
            }
        }
        Some(cells)
    }
}

/// Graph scale selection in canonical channel units; independent of gauge clipping.
///
/// # Examples
///
/// ```
/// use dashboard_config::{GraphRange, default_config};
/// let draft = default_config();
/// assert_eq!(
///     draft
///         .widgets
///         .first()
///         .map(|widget| widget.display.graph_range),
///     Some(GraphRange::Auto),
///     "default history expands"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum GraphRange {
    /// Runtime expands its configured initial range to include qualified history.
    Auto,
    /// Fixed finite ordered limits; out-of-range samples are not numerically falsified.
    Fixed {
        /// Lower canonical limit within the channel's editor domain.
        min: f32,
        /// Upper canonical limit, strictly greater than `min`.
        max: f32,
    },
}

/// Whether the widget requests a decoration. Capability checks still govern rendering.
/// Both binary and JSON configurations use the original Boolean values.
///
/// # Examples
///
/// ```
/// use dashboard_config::DisplayToggle;
/// assert!(
///     DisplayToggle::from(true).enabled(),
///     "a selected decoration stays enabled"
/// );
/// assert!(
///     !bool::from(DisplayToggle::Hidden),
///     "hidden serializes as false"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum DisplayToggle {
    /// Do not request this decoration.
    Hidden,
    /// Request the decoration where supported.
    Shown,
}

impl DisplayToggle {
    /// Returns whether this decoration was requested, regardless of available space.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::DisplayToggle;
    /// assert!(!DisplayToggle::Hidden.enabled(), "no decoration requested");
    /// ```
    #[inline]
    #[must_use = "check the requested visibility before drawing the decoration"]
    pub const fn enabled(self) -> bool { matches!(self, Self::Shown) }
}

impl From<bool> for DisplayToggle {
    /// Returns the visibility request corresponding to the stored Boolean `value`.
    ///
    /// Trend and AFR choices retain their Boolean wire representation in
    /// [`visibility_uses_original_boolean_wire_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/model.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Shown } else { Self::Hidden } }
}

impl From<DisplayToggle> for bool {
    /// Returns the original Boolean wire representation of `value`.
    ///
    /// Trend and AFR choices retain their Boolean wire representation in
    /// [`visibility_uses_original_boolean_wire_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/model.rs).
    #[inline]
    fn from(value: DisplayToggle) -> Self { value.enabled() }
}

/// Per-widget numeric/graph/statistic presentation; does not alter raw measurements.
///
/// # Examples
///
/// ```
/// use dashboard_config::{DisplayOptions, default_config};
/// let draft = default_config();
/// let boost: Option<DisplayOptions> = draft.widgets.first().map(|widget| widget.display);
/// assert_eq!(
///     boost.map(|display| (display.decimals, display.trend.enabled())),
///     Some((2, false)),
///     "boost precision and decorations"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayOptions {
    /// Numeric fractional digits, 0..=3 after validation.
    pub decimals: u8,
    /// Show the historical trace when the widget layout supports it.
    pub graph: bool,
    /// Show accumulated average decoration.
    pub average: bool,
    /// Show accumulated minimum and maximum decoration.
    pub extrema: bool,
    /// Show time-based trend decoration.
    pub trend: DisplayToggle,
    /// Legacy AFR mirror; must equal `advanced.readout.includes_afr()` and be lambda-only.
    pub afr: DisplayToggle,
    /// Canonical historical trace limits; fixed endpoints must be finite and ordered.
    pub graph_range: GraphRange,
}

/// Data modes where an enabled warning rule may participate.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Applicability, default_config};
/// assert!(
///     default_config()
///         .widgets
///         .iter()
///         .all(|widget| widget.warning.applicability == Applicability::DemoOnly),
///     "default examples are synthetic"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Applicability {
    /// Synthetic/demo operation only; cannot enable live vehicle warnings.
    DemoOnly,
    /// Both modes, still subject to runtime sample quality and deployment qualification.
    VehicleAndDemo,
}

/// Warning predicate and hysteresis ordering; thresholds use raw canonical samples.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, LimitMode, Placement, Span, default_widget};
/// let tile = default_widget(
///     Channel::Battery,
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// assert_eq!(
///     tile.warning.mode,
///     LimitMode::Low,
///     "voltage uses a low threshold"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LimitMode {
    /// Trigger at/above the high threshold; clear at/below a strictly smaller threshold.
    High,
    /// Scalar: trigger at/below threshold; clear at/above a strictly larger threshold.
    /// Ignition: trigger strictly below threshold; clear at/above an equal-or-larger threshold.
    /// Ignition thresholds are nonpositive signed degrees and do not change raw RET status.
    Low,
    /// Lambda-only absolute deviation from target with load qualification and high-style hysteresis.
    LambdaDeviation,
    /// Trigger outside the outer window; clear inside the smaller inner window.
    OutsideWindow,
    /// Trigger inside the inner window; clear outside the larger outer window.
    InsideWindow,
}

/// Raw-sample warning settings; custom wire adapters flatten [`crate::AdvancedWarning`].
/// Disabled rules still require valid fields, avoiding latent invalid state on re-enabling.
///
/// # Examples
///
/// ```
/// use dashboard_config::{WarningSettings, default_config};
/// let draft = default_config();
/// let first: Option<&WarningSettings> = draft.widgets.first().map(|widget| &widget.warning);
/// assert_eq!(
///     first.map(|rule| rule.enabled),
///     Some(false),
///     "boost warnings start disabled"
/// );
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct WarningSettings {
    /// Whether this valid rule participates in warning evaluation.
    pub enabled: bool,
    /// Allowed data modes; does not replace sample qualification.
    pub applicability: Applicability,
    /// Predicate and threshold-ordering rule.
    pub mode: LimitMode,
    /// Trigger threshold or lower window edge; lambda deviation admits 0..=2.
    /// Ignition uses strict raw degrees < trigger with -327.68 <= trigger <= clear <= 0.
    pub trigger: f32,
    /// Clear threshold or lower clear-window edge; ordered hysteresis is mandatory.
    /// Ignition permits equality with trigger and clears at raw degrees >= clear.
    pub clear: f32,
    /// Minimum load percent for load-qualified lambda evaluation, 0..=100; ignition requires zero.
    pub min_load_percent: f32,
    /// Required continuous trigger duration in milliseconds, 1..=30,000.
    pub on_ms: u16,
    /// Required continuous clear duration in milliseconds, 1..=30,000.
    pub off_ms: u16,
    /// Printable nonblank warning label, at most twenty bytes.
    pub message: String<MAX_WARNING_MESSAGE_BYTES>,
    /// Upper window edges, latching and snooze controls.
    pub advanced: crate::AdvancedWarning,
}

/// View scope considered by the dashboard warning presentation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{WarningScope, default_config};
/// assert_eq!(
///     default_config().warnings.scope,
///     WarningScope::AllViews,
///     "warnings include other pages"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningScope {
    /// Consider eligible rules from every configured view.
    AllViews,
    /// Consider eligible rules only from the selected view.
    CurrentView,
}
/// Bounded popup page layout; rule evaluation is independent of presentation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{WarningMode, default_config};
/// assert_eq!(
///     default_config().warnings.mode,
///     WarningMode::CycleOne,
///     "one alert per page"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningMode {
    /// Present one eligible warning per page.
    CycleOne,
    /// Present up to three eligible warnings per page.
    ListThree,
}
/// Dashboard popup selection and time-based paging policy.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Field, WarningPresentation, default_config, validate};
/// let mut draft: dashboard_config::Config = default_config();
/// draft.warnings = WarningPresentation {
///     page_ms: 499,
///     ..draft.warnings
/// };
/// assert_eq!(
///     validate(draft).err().map(|error| error.field),
///     Some(Field::WarningPage),
///     "interval below 500 ms"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarningPresentation {
    /// Eligible view set.
    pub scope: WarningScope,
    /// Number of warnings presented per page.
    pub mode: WarningMode,
    /// Page interval in milliseconds, 500..=10,000 after validation.
    pub page_ms: u16,
}

/// Closed documentary catalogue key; see [`crate::definition`] for exact byte/formula provenance.
/// Candidate membership never proves compatibility with the installed ECU or enables traffic.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, DefinitionId, definition};
/// assert_eq!(
///     definition(DefinitionId::ObdOil5c).channel,
///     Some(Channel::Oil),
///     "oil metadata belongs to the oil channel"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefinitionId {
    /// No request and no decoder.
    Disabled,
    /// Generic service 01/PID 05 coolant-temperature definition.
    ObdCoolant05,
    /// Generic service 01/PID 0F intake-temperature definition.
    ObdIntake0f,
    /// Generic service 01/PID 5C oil-temperature definition.
    ObdOil5c,
    /// Generic service 01/PID 42 control-module voltage definition.
    ObdVoltage42,
    /// Candidate PID 0B minus PID 33 pressure; scaling/provenance constraints unresolved.
    ObdMapMinusAmbient,
    /// Candidate PID 24 lambda; sensor/scaling qualification unresolved.
    ObdLambda24,
    /// Candidate PID 34 lambda; sensor/scaling qualification unresolved.
    ObdLambda34,
    /// Documentary Simos DID 11CD coolant candidate.
    SimosCoolant11cd,
    /// Documentary Simos DID 202F oil candidate.
    SimosOil202f,
    /// Documentary Simos DID 1001 intake candidate.
    SimosIntake1001,
    /// Documentary Simos DID 14A6 voltage candidate.
    SimosVoltage14a6,
    /// Documentary DID 39C0 minus 13CA derived-pressure candidate.
    SimosMapMinusAmbient,
    /// Documentary DID 10C0 actual-lambda candidate.
    SimosLambda10c0,
    /// Historical DSG DID 2104 lead; not exact DQ381 support evidence.
    DsgOil2104,
    /// No established measured-EGT request/decoder; modeled temperatures are not substitutes.
    UnresolvedEgt,
}

/// Declarative request shape, constrained to the selected catalogue definition by validation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Access, DefinitionId, definition};
/// assert_eq!(
///     definition(DefinitionId::ObdCoolant05).access,
///     Access::Obd01 { pid: 5 },
///     "documentary coolant PID"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Access {
    /// No request metadata.
    None,
    /// Generic current-data service 01 request.
    Obd01 {
        /// Parameter identifier following service 01.
        pid: u8,
    },
    /// UDS `ReadDataByIdentifier` metadata; candidate routes may remain disabled.
    ReadDid22 {
        /// Big-endian wire identifier following service 22.
        did: u16,
    },
    /// Two independent pressure inputs requiring common provenance and bounded age/skew.
    MapMinusAmbient {
        /// Absolute manifold-pressure PID.
        map_pid: u8,
        /// Absolute atmospheric-pressure PID.
        ambient_pid: u8,
    },
    /// Documentary UDS pressure pair; neither absolute input alone is relative boost.
    DidMapMinusAmbient {
        /// Absolute manifold-pressure DID.
        map_did: u16,
        /// Absolute atmospheric-pressure DID.
        ambient_did: u16,
    },
    /// Request bytes have not been established.
    Unresolved,
}

/// Fixed documentary decoders, never user-authored expressions. Catalogue
/// descriptions specify reply shape, byte selection, units and applicability.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Decoder, DefinitionId, definition};
/// assert_eq!(
///     definition(DefinitionId::ObdVoltage42).decoder,
///     Decoder::Be16Millivolts,
///     "voltage scaling metadata"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decoder {
    /// No conversion.
    None,
    /// Unsigned one-byte temperature offset; see the selected definition's reply shape.
    TemperatureAminus40,
    /// Unsigned big-endian millivolt data converted to volts.
    Be16Millivolts,
    /// Unqualified two-PID pressure difference; no executable binding implied.
    MapDifferenceWithScalingPrerequisites,
    /// Unqualified wideband-lambda conversion; scaling and sensor identity remain required.
    WidebandLambdaWithScalingPrerequisites,
    /// Documentary big-endian oil-temperature conversion with the source's exact offset.
    Be16KelvinTenths,
    /// Documentary unsigned intake-temperature conversion.
    IntakeThreeQuartersMinus48,
    /// Documentary unsigned voltage conversion.
    Voltage13Over128,
    /// Documentary two-DID pressure conversion with distinct input scalings.
    SimosMapDifference,
    /// Documentary unsigned big-endian actual-lambda conversion.
    Be16LambdaOver1024,
    /// Documentary signed little-endian Celsius value; exact TCU semantics unqualified.
    Le16SignedCelsius,
    /// No conversion formula established.
    Unresolved,
}

/// Documentary strength of a catalogue entry, separate from live deployment qualification.
///
/// # Examples
///
/// ```
/// use dashboard_config::{DefinitionId, Evidence, definition};
/// assert_eq!(
///     definition(DefinitionId::UnresolvedEgt).evidence,
///     Evidence::Unresolved,
///     "no established measured EGT binding"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    /// Selection intentionally supplies no data.
    Disabled,
    /// Generic OBD definition; actual controller support still needs capability qualification.
    GenericObd,
    /// Source-backed research candidate, not an admitted live binding.
    DocumentedCandidate,
    /// Required measurement/request evidence is unavailable.
    Unresolved,
}
/// Request/response routing selection; validation never establishes actual bus reachability.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, DefinitionId, Route, definition};
/// let source = definition(DefinitionId::DsgOil2104).source(Channel::Dsg);
/// assert_eq!(
///     source.route,
///     Route::Unknown,
///     "documentary gearbox data supplies no route"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Route {
    /// Use the explicitly qualified deployment route supplied by runtime admission.
    DeploymentProfile,
    /// Explicit distinct 11-bit CAN IDs; functional request 0x7DF is rejected.
    Physical11 {
        /// Physical request ID, 0..=0x7FF excluding 0x7DF and `response`.
        request: u16,
        /// Response ID, 0..=0x7FF and distinct from `request`.
        response: u16,
    },
    /// No route established; resolution remains unavailable.
    Unknown,
}
/// Requested acquisition schedule; disabled or unqualified sources cannot become live by setting a period.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, DefinitionId, Poll, definition};
/// let disabled = definition(DefinitionId::Disabled).source(Channel::Oil);
/// assert_eq!(
///     disabled.poll,
///     Poll::Off,
///     "disabled sources are not scheduled"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Poll {
    /// Do not schedule this source.
    Off,
    /// Period bounded by [`crate::minimum_period`] and 10,000 milliseconds.
    EveryMs(
        /// Requested interval in milliseconds; not a real-time delivery guarantee.
        u16,
    ),
}
/// Per-channel documentary binding; duplicated metadata must match its closed catalogue entry.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, ChannelSource, DefinitionId, definition};
/// let source: ChannelSource = definition(DefinitionId::ObdVoltage42).source(Channel::Battery);
/// assert_eq!(
///     source.freshness_ms, 2_000,
///     "default voltage freshness in milliseconds"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSource {
    /// Catalogue identity validated against the owning channel.
    pub definition: DefinitionId,
    /// Exact catalogue request metadata; arbitrary user-authored requests are rejected.
    pub access: Access,
    /// Exact catalogue conversion identity.
    pub decoder: Decoder,
    /// Exact catalogue evidence classification.
    pub evidence: Evidence,
    /// Explicit or deployment-supplied routing selection.
    pub route: Route,
    /// Requested schedule, subject to source/transport admission.
    pub poll: Poll,
    /// Accepted sample lifetime in milliseconds, 1..=channel freshness cap.
    pub freshness_ms: u16,
}

/// Basis of the supplied ethanol percentage; volume input requires density conversion.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Blend, BlendBasis};
/// assert_eq!(
///     Blend::illustrative().basis,
///     BlendBasis::Volume,
///     "example composition uses volume"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendBasis {
    /// Percentage of total blend mass.
    Mass,
    /// Percentage of total blend volume at the declared density reference.
    Volume,
}
/// Provenance label for the supplied composition, not an automatic sensor observation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Blend, CompositionOrigin};
/// assert_eq!(
///     Blend::illustrative().composition_origin,
///     CompositionOrigin::Assumed,
///     "an illustration is not a measurement"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompositionOrigin {
    /// Manually assumed composition; a pump E5 label is not a measured percentage.
    Assumed,
    /// User declares a measured composition; measured volume requires a common density temperature.
    Measured,
}
/// Temperature basis for component densities; no temperature compensation is performed.
///
/// # Examples
///
/// ```
/// use dashboard_config::{
///     Blend,
///     CompositionOrigin,
///     DensityReference,
///     Field,
///     Fuel,
///     default_config,
///     validate,
/// };
/// let mut draft: dashboard_config::Config = default_config();
/// draft.fuel = Fuel::ethanol_blend(Blend {
///     composition_origin: CompositionOrigin::Measured,
///     density_reference: DensityReference::UnknownAssumed,
///     ..Blend::illustrative()
/// });
/// assert_eq!(
///     validate(draft).err().map(|error| error.field),
///     Some(Field::FuelReference),
///     "measured volume requires a shared temperature"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum DensityReference {
    /// Common reference is unknown/assumed; disallowed for declared measured volume composition.
    UnknownAssumed,
    /// Both densities refer to one finite temperature.
    CommonCelsius(
        /// Reference degrees Celsius, -30..=60 after validation.
        f32,
    ),
}
/// Explicit two-component stoichiometric assumption; accepted bounds are modeling limits.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Blend, Fuel};
/// let mixture = Blend {
///     percent: 5.0,
///     ..Blend::illustrative()
/// };
/// assert_eq!(
///     Fuel::ethanol_blend(mixture).blend(),
///     Some(mixture),
///     "the percentage is not rescaled"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blend {
    /// Ethanol mass/volume percent according to `basis`, finite 0..=100.
    pub percent: f32,
    /// Mass fractions are direct; volume fractions are converted using both densities.
    pub basis: BlendBasis,
    /// User-supplied composition provenance, not ECU evidence.
    pub composition_origin: CompositionOrigin,
    /// Shared density temperature declaration; no thermal expansion model is applied.
    pub density_reference: DensityReference,
    /// Gasoline stoichiometric air/fuel mass ratio, 5..=25 and greater than ethanol's ratio.
    pub gasoline_stoich: f32,
    /// Ethanol stoichiometric air/fuel mass ratio, 5..=25.
    pub ethanol_stoich: f32,
    /// Gasoline density in kg/L, finite 0.5..=1.2.
    pub gasoline_density: f32,
    /// Ethanol density in kg/L, finite 0.5..=1.2.
    pub ethanol_density: f32,
}

impl Blend {
    /// Return opt-in example inputs, not measured Shell fuel or a measured density
    /// reference temperature. E5 does not establish this percentage.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Blend, CompositionOrigin};
    /// let example = Blend::illustrative();
    /// assert_eq!(
    ///     example.composition_origin,
    ///     CompositionOrigin::Assumed,
    ///     "illustration only"
    /// );
    /// assert_eq!(
    ///     example.percent.to_bits(),
    ///     0.0_f32.to_bits(),
    ///     "no ethanol assumed"
    /// );
    /// ```
    #[inline]
    #[must_use = "review fuel assumptions before applying the example"]
    pub const fn illustrative() -> Self {
        Self {
            percent: 0.0,
            basis: BlendBasis::Volume,
            composition_origin: CompositionOrigin::Assumed,
            density_reference: DensityReference::UnknownAssumed,
            gasoline_stoich: 14.7,
            ethanol_stoich: 9.0,
            gasoline_density: 0.737,
            ethanol_density: 0.789,
        }
    }
}

/// Numeric inputs common to mass and volume ethanol percentages.
///
/// The enclosing [`Fuel`] variant supplies basis and provenance. Use [`Blend`] when editing
/// the complete record, including that choice. Densities are validated for
/// both modes even though only volume conversion uses them.
///
/// # Examples
///
/// ```
/// use dashboard_config::{BlendBasis, BlendInputs, CompositionOrigin, DensityReference, Fuel};
///
/// let inputs = BlendInputs {
///     percent: 5.0,
///     density_reference: DensityReference::UnknownAssumed,
///     gasoline_stoich: 14.7,
///     ethanol_stoich: 9.0,
///     gasoline_density: 0.737,
///     ethanol_density: 0.789,
/// };
/// let fuel = Fuel::MassBlend {
///     origin: CompositionOrigin::Assumed,
///     inputs,
/// };
/// assert_eq!(
///     fuel.blend().map(|record| record.basis),
///     Some(BlendBasis::Mass),
///     "formula selects mass"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendInputs {
    /// Ethanol percentage in the enclosing variant's basis, finite 0..=100 after validation.
    pub percent: f32,
    /// Common temperature declaration for the two densities.
    pub density_reference: DensityReference,
    /// Gasoline air/fuel mass ratio, 5..=25 and greater than ethanol's ratio after admission.
    pub gasoline_stoich: f32,
    /// Ethanol air/fuel mass ratio, 5..=25 after admission.
    pub ethanol_stoich: f32,
    /// Gasoline density in kg/L, 0.5..=1.2 after admission.
    pub gasoline_density: f32,
    /// Ethanol density in kg/L, 0.5..=1.2 after admission.
    pub ethanol_density: f32,
}

impl BlendInputs {
    /// Return the fields of `blend` shared by both formulas without validation or unit conversion.
    /// Use [`Fuel::ethanol_blend`] to retain its original basis.
    ///
    /// Mass and volume inputs preserve their respective endpoints in
    /// [`fuel_mass_volume_and_endpoints_match_independent_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    #[inline]
    const fn new(blend: Blend) -> Self {
        Self {
            percent: blend.percent,
            density_reference: blend.density_reference,
            gasoline_stoich: blend.gasoline_stoich,
            ethanol_stoich: blend.ethanol_stoich,
            gasoline_density: blend.gasoline_density,
            ethanol_density: blend.ethanol_density,
        }
    }

    /// Return the original values with `basis` and `origin` without scaling the percentage.
    /// For instance, a mass fraction of 5% stays 5% in an exported mass record.
    ///
    /// Mass and volume inputs preserve their respective endpoints in
    /// [`fuel_mass_volume_and_endpoints_match_independent_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    #[inline]
    #[must_use = "the reconstructed blend retains the original basis and origin"]
    pub(super) const fn with_basis(
        self,
        basis: BlendBasis,
        origin: CompositionOrigin,
    ) -> Blend {
        Blend {
            percent: self.percent,
            basis,
            composition_origin: origin,
            density_reference: self.density_reference,
            gasoline_stoich: self.gasoline_stoich,
            ethanol_stoich: self.ethanol_stoich,
            gasoline_density: self.gasoline_density,
            ethanol_density: self.ethanol_density,
        }
    }
}

/// Assumption used to derive equivalent AFR from lambda. Never a measured or commanded AFR target.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Blend, BlendBasis, Fuel, default_config, validate};
///
/// let mut draft: dashboard_config::Config = default_config();
/// draft.fuel = Fuel::ethanol_blend(Blend {
///     percent: 100.0,
///     basis: BlendBasis::Mass,
///     ..Blend::illustrative()
/// });
/// let ratio = validate(draft).map(|config| config.stoich().to_bits());
/// assert_eq!(ratio, Ok(9.0_f32.to_bits()), "pure ethanol endpoint");
/// ```
// Mass and volume require different calculations and reference checks. Make
// that decision explicit in the tag instead of embedding a second discriminator
// in the large variant. Keep the one-byte origin next to the mode tag so
// the shared numeric payload fits 28 bytes even with a temperature.
// Never persist these Rust ordinals. The fuel_wire codec keeps the V1-V7
// JSON tags and Postcard index 2 plus the original basis field.
#[derive(Clone, Copy, PartialEq)]
pub enum Fuel {
    /// Conventional 14.7 air/fuel mass-ratio display equivalence.
    EquivalentGasoline,
    /// Explicit user-selected stoichiometric ratio.
    Stoichiometric {
        /// Finite air/fuel mass ratio in 5..=25.
        ratio: f32,
    },
    /// Use the ethanol mass percentage directly.
    MassBlend {
        /// Assumed or user-declared measured mass percentage.
        origin: CompositionOrigin,
        /// Mass inputs awaiting validation.
        inputs: BlendInputs,
    },
    /// Convert a volume percentage using both component densities.
    VolumeBlend {
        /// Measured volume requires a shared reference temperature.
        origin: CompositionOrigin,
        /// Volume inputs awaiting validation.
        inputs: BlendInputs,
    },
}

impl Fuel {
    /// Return the formula specified by `blend` without validating or rounding its values.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Blend, BlendBasis, Fuel};
    ///
    /// let fuel = Fuel::ethanol_blend(Blend {
    ///     basis: BlendBasis::Mass,
    ///     ..Blend::illustrative()
    /// });
    /// assert!(matches!(fuel, Fuel::MassBlend { .. }), "mass is explicit");
    /// ```
    #[inline]
    #[must_use = "the fuel selection is returned without changing the draft"]
    pub const fn ethanol_blend(blend: Blend) -> Self {
        match blend.basis {
            BlendBasis::Mass => {
                Self::MassBlend {
                    origin: blend.composition_origin,
                    inputs: BlendInputs::new(blend),
                }
            }
            BlendBasis::Volume => {
                Self::VolumeBlend {
                    origin: blend.composition_origin,
                    inputs: BlendInputs::new(blend),
                }
            }
        }
    }

    /// Return the complete editable blend, or `None` for equivalent and explicit ratios.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Blend, Fuel};
    ///
    /// let original = Blend::illustrative();
    /// let restored = Fuel::ethanol_blend(original).blend();
    /// assert_eq!(restored, Some(original), "basis and densities survive");
    /// assert_eq!(
    ///     Fuel::EquivalentGasoline.blend(),
    ///     None,
    ///     "no composition was declared"
    /// );
    /// ```
    #[inline]
    #[must_use = "inspect the returned composition before editing blend fields"]
    pub const fn blend(self) -> Option<Blend> {
        match self {
            Self::EquivalentGasoline | Self::Stoichiometric { ratio: _ } => None,
            Self::MassBlend { origin, inputs } => Some(inputs.with_basis(BlendBasis::Mass, origin)),
            Self::VolumeBlend { origin, inputs } => Some(inputs.with_basis(BlendBasis::Volume, origin)),
        }
    }
}

/// Keep both blend modes within the original 32-byte inline boot budget.
const _: () = assert!(size_of::<Fuel>() <= 32, "fuel exceeds the inline boot budget");

// Host pointer widths are not a substitute for the target's actual layout.
// v6 adds the 16-byte BLE selection. Whole-image RAM/stack gates remain separate.
#[cfg(target_pointer_width = "32")]
/// 32-bit schema storage ceiling; does not establish whole-image RAM or stack headroom.
const _: () = assert!(size_of::<Config>() <= 14_596, "configuration exceeds target storage");

#[cfg(target_pointer_width = "32")]
/// Preserve the pre-group widget storage ceiling; sixty-four instances share configuration storage.
const _: () = assert!(size_of::<Widget>() <= 220, "widget exceeds target storage");

#[cfg(test)]
/// Wire regressions for the two typed decoration requests.
mod display_tests {
    use super::{Channel, DisplayToggle, Placement, Span};
    use crate::default_widget;

    /// Compares the complete flat display record to the historical Boolean layout.
    ///
    /// # Panics
    /// Panics if any visibility combination changes bytes, fails round-trip or admits an invalid Boolean.
    #[test]
    fn visibility_uses_original_boolean_wire_values() {
        let widget = default_widget(
            Channel::Boost,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        for trend in [false, true] {
            for afr in [false, true] {
                let mut display = widget.display;
                display.trend = DisplayToggle::from(trend);
                display.afr = DisplayToggle::from(afr);
                let mut bytes = [0; 7];
                let expected = [2, 0, 0, 1, u8::from(trend), u8::from(afr), 0];
                assert_eq!(
                    postcard::to_slice(&display, &mut bytes).as_deref(),
                    Ok(expected.as_slice())
                );
                assert_eq!(postcard::from_bytes(&expected), Ok(display));
            }
        }
        for invalid in [[2, 0, 0, 1, 2, 0, 0], [2, 0, 0, 1, 0, 2, 0]] {
            assert_eq!(
                postcard::from_bytes::<super::DisplayOptions>(&invalid),
                Err(postcard::Error::DeserializeBadBool)
            );
        }
    }

    /// JSON flags remain Booleans even though Rust uses named variants.
    ///
    /// # Panics
    /// Panics if the human-readable wire accepts numbers or enum tags in place of Booleans.
    #[cfg(feature = "json")]
    #[test]
    fn json_visibility_rejects_non_boolean_values() {
        for (text, expected) in [("false", DisplayToggle::Hidden), ("true", DisplayToggle::Shown)] {
            assert!(
                matches!(serde_json::from_str::<DisplayToggle>(text), Ok(value) if value == expected),
                "read the historical Boolean"
            );
            assert!(
                matches!(serde_json::to_string(&expected), Ok(value) if value == text),
                "emit a JSON Boolean"
            );
        }
        for invalid in ["0", "1", "null", r#""Shown""#] {
            assert!(
                serde_json::from_str::<DisplayToggle>(invalid).is_err(),
                "unexpected visibility value {invalid}"
            );
        }
    }
}
