//! Portable bounded model. Serde enforces shape/capacity; [`crate::validate()`] admits semantics.
//! Numeric display limits and documentary decoder selections do not qualify vehicle requests.
use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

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
    pub warning_colors: crate::WarningColors,
    /// Screen-specific input routes with a reserved Y recovery hold.
    pub controls: crate::ControlMap,
    /// Per-channel history duration, 10..=900 seconds, indexed by channel.
    pub history_seconds: [u16; 8],
    /// Reduce decorative animation; does not change sensor freshness or warning thresholds.
    pub reduced_motion: bool,
    /// Dashboard RGB policy; independent of standalone BLE-probe status colors.
    pub led: crate::LedSettings,
    /// Default mounting inherited by views without an override and by diagnostic screens.
    pub orientation: crate::Orientation,
    /// Optional adapter selection and bounded transport timeouts; contains no bond secrets.
    pub ble: crate::BleSettings,
}

/// Named view; widgets reference its ID rather than its position in [`Config::views`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    /// Unique nonzero identifier within the configuration.
    pub id: u8,
    /// Nonblank printable ASCII, at most fourteen bytes after admission.
    pub name: String<MAX_VIEW_NAME_BYTES>,
    /// Mounting override; explicit JSON `null` inherits the device default.
    #[serde(deserialize_with = "crate::orientation::required_override")]
    pub orientation: Option<crate::Orientation>,
}

impl Config {
    /// Return effective mounting for the first view matching `id`, or `None` if absent.
    /// No validation occurs here; admission separately rejects duplicate IDs.
    pub fn view_orientation(
        &self,
        id: u8,
    ) -> Option<crate::Orientation> {
        self.views
            .iter()
            .find(|view| view.id == id)
            .map(|view| view.orientation.unwrap_or(self.orientation))
    }
}

/// One scalar or four-cylinder presentation and optional shared warning rule, placed within its referenced view.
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

/// Stable eight-channel order shared by arrays, source selection and runtime models.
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
    pub const fn index(self) -> usize { self as usize }

    /// Return the default short ASCII label; custom widget labels are independent.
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
    pub const fn freshness_cap(self) -> u16 {
        match self {
            Self::Boost | Self::Lambda => 500,
            Self::Battery => 2_000,
            _ => 3_000,
        }
    }

    /// Return inclusive editor bounds in canonical bar, volts, lambda or degrees Celsius.
    /// These are admission domains, not recommended engine operating limits.
    pub const fn domain(self) -> (f32, f32) {
        match self {
            Self::Boost => (-1.0, 10.0),
            Self::Battery => (0.0, 65.535),
            Self::Lambda => (0.01, 10.0),
            _ => (-100.0, 2_000.0),
        }
    }
}

/// Stable flat widget selector; first eight wire variants retain the historical scalar order.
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
    pub const fn label(self) -> &'static str {
        match self.scalar() {
            Some(channel) => channel.label(),
            None => "IGN RETARD",
        }
    }

    /// Return canonical representation bounds; signed degrees for the group, never safety limits.
    pub const fn domain(self) -> (f32, f32) {
        match self.scalar() {
            Some(channel) => channel.domain(),
            None => (-327.68, 327.67),
        }
    }
}
impl From<Channel> for WidgetChannel {
    /// Return the widget selector preserving the exact scalar identity of `channel`.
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
    pub const fn columns(self) -> u8 { if matches!(self, Self::OneByOne) { 1 } else { 2 } }

    /// Return vertical cell count, always one or two.
    pub const fn rows(self) -> u8 { if matches!(self, Self::TwoByTwo) { 2 } else { 1 } }
}

/// Candidate logical grid rectangle; checked conversion prevents overflow/out-of-panel access.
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
    pub fn rect(self) -> Option<PixelRect> { self.rect_in(crate::Geometry::Landscape) }

    /// Return pixel bounds within `geometry`, or `None` if addition overflows or any edge is outside.
    /// No overlap check occurs here; configuration validation handles inter-widget occupancy.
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
            width: right - x,
            height: bottom - y,
        })
    }

    /// Return a row-major landscape occupancy mask, or `None` for invalid placement.
    pub fn occupied(self) -> Option<u8> { self.occupied_in(crate::Geometry::Landscape) }

    /// Return row-major eight-cell mask in `geometry`, or `None` for invalid bounds.
    /// Bit zero is the top-left dashboard cell; validation precedes all shifts/additions.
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

/// Per-widget numeric/graph/statistic presentation; does not alter raw measurements.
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
    pub trend: bool,
    /// Legacy AFR mirror; must equal `advanced.readout.includes_afr()` and be lambda-only.
    pub afr: bool,
    /// Canonical historical trace limits; fixed endpoints must be finite and ordered.
    pub graph_range: GraphRange,
}

/// Data modes where an enabled warning rule may participate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Applicability {
    /// Synthetic/demo operation only; cannot enable live vehicle warnings.
    DemoOnly,
    /// Both modes, still subject to runtime sample quality and deployment qualification.
    VehicleAndDemo,
}

/// Warning predicate and hysteresis ordering; thresholds use raw canonical samples.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningScope {
    /// Consider eligible rules from every configured view.
    AllViews,
    /// Consider eligible rules only from the selected view.
    CurrentView,
}
/// Bounded popup page layout; rule evaluation is independent of presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningMode {
    /// Present one eligible warning per page.
    CycleOne,
    /// Present up to three eligible warnings per page.
    ListThree,
}
/// Dashboard popup selection and time-based paging policy.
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
    /// UDS ReadDataByIdentifier metadata; candidate routes may remain disabled.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendBasis {
    /// Percentage of total blend mass.
    Mass,
    /// Percentage of total blend volume at the declared density reference.
    Volume,
}
/// Provenance label for the supplied composition, not an automatic sensor observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompositionOrigin {
    /// Manually assumed composition; a pump E5 label is not a measured percentage.
    Assumed,
    /// User declares a measured composition; measured volume requires a common density temperature.
    Measured,
}
/// Temperature basis for component densities; no temperature compensation is performed.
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
    /// Copy the fields of `blend` shared by both formulas without validation or unit conversion.
    /// Use [`Fuel::ethanol_blend`] to retain its original basis.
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

    /// Pair the original values with `basis` and the supplied `origin` without scaling the percentage.
    /// For instance, a mass fraction of 5% stays 5% in an exported mass record.
    #[inline]
    #[must_use]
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
/// let mut draft = default_config();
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
    /// Select the formula specified by `blend` without validating or rounding its values.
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
    #[must_use]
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
    #[must_use]
    pub const fn blend(self) -> Option<Blend> {
        match self {
            Self::EquivalentGasoline | Self::Stoichiometric { .. } => None,
            Self::MassBlend { origin, inputs } => Some(inputs.with_basis(BlendBasis::Mass, origin)),
            Self::VolumeBlend { origin, inputs } => Some(inputs.with_basis(BlendBasis::Volume, origin)),
        }
    }
}

// Both the old niche-filled enum and the new mode-specific storage fit one
// 32-byte slot. No heap indirection is available at firmware boot.
const _: () = assert!(size_of::<Fuel>() <= 32);

// Host pointer widths are not a substitute for the target's actual layout.
// v6 adds the 16-byte BLE selection. Whole-image RAM/stack gates remain separate.
#[cfg(target_pointer_width = "32")]
/// 32-bit schema storage ceiling; does not establish whole-image RAM or stack headroom.
const _: () = assert!(size_of::<Config>() <= 14_596);

#[cfg(target_pointer_width = "32")]
/// Preserve the pre-group widget storage ceiling; sixty-four instances share configuration storage.
const _: () = assert!(size_of::<Widget>() <= 220);
