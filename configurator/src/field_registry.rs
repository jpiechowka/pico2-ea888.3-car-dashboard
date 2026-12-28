//! Bounded discovery of browser editing fields; labels are data, never selectors.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner};
//! use dashboard_configurator::editor::Editor;
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
//!     assert!(matches!(target,Ok(field) if field.dom_id()=="studio-field-v-0-viewname"),"first view name");
//! }
//! ```
use core::fmt;

use crate::config::{
    BlendInputs,
    ButtonId,
    Channel,
    ColorRole,
    Config,
    ControlError,
    ControlPage,
    DensityReference,
    Field,
    Fuel,
    GraphRange,
    LedPatternKind,
    LimitMode,
    Poll,
    Route,
    ValidationLocation,
    Widget,
    WidgetChannel,
};
use crate::diagnostic::Draft;
use crate::editor::{
    BleField,
    Editor,
    EditorError,
    FuelField,
    InspectionOwner,
    InspectionTarget,
    LedField,
    RawField,
    ResolvedInspection,
    SourceField,
    WidgetField,
};
use crate::json_draft::JsonDraft;
use crate::workspace::{GroupId, Workspace};

/// Object family over which a descriptor expands; indices refer to the inspected candidate.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{FieldKey, Registry, Scope};
/// assert_eq!(
///     Registry::descriptor(FieldKey::ViewName).scope,
///     Scope::View,
///     "one name per view"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// One configuration-wide setting.
    Root,
    /// One entry per candidate view, including duplicate IDs.
    View,
    /// One entry per candidate widget, including duplicate IDs.
    Widget,
    /// One entry per fixed acquisition channel.
    Channel,
    /// One entry per retained widget band.
    Band,
    /// Separate normal and warning patterns.
    Led,
    /// Every onboard button on each control page.
    ButtonTap,
    /// Ordinary holds, excluding the reserved Y recovery hold.
    ButtonHold,
    /// One encoder binding per control page.
    Encoder,
}
/// Capabilities used by widget controls, independent of validation and retained repairs.
enum WidgetRequirement {
    /// No widget-specific restriction.
    Any,
    /// Single numerical channel.
    Scalar,
    /// Per-cylinder ignition display.
    Ignition,
    /// A visible gauge scale.
    Gauge,
    /// A style with history.
    History,
    /// Visible history with manually configured bounds.
    FixedGraph,
    /// Statistics overlay.
    Statistics,
    /// Peak, reference or gauge-band markers.
    Markers,
    /// Space for band labels.
    BandLabels,
    /// Boost pressure with a secondary display.
    Secondary,
    /// Lambda load gating.
    Lambda,
    /// A warning with both low and high endpoints.
    Window,
}
/// Defines keys and descriptors together so every key has exactly one lookup row.
///
/// Rows supply object scope, navigation destination, display label and search aliases;
/// generated documentation carries the same binding metadata.
///
/// Each expanded key resolves to the same metadata as its catalogue row.
/// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
macro_rules! registry {
    ($($key:ident, $scope:ident, $workspace:ident, $group:ident, $label:literal, $aliases:literal,$requirement:ident;)*) => {
        /// Stable field identity independent of candidate position or DOM lifetime.
        ///
        /// # Examples
        ///
        /// ```rust
        /// use dashboard_configurator::field_registry::{FieldKey, Registry, Scope};
        /// assert_eq!(
        ///     Registry::descriptor(FieldKey::BootView).scope,
        ///     Scope::Root,
        ///     "one boot selection"
        /// );
        /// ```
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum FieldKey { $(#[doc = concat!($label, ". Scope: `", stringify!($scope), "`; workspace/group: `", stringify!($workspace), "` / `", stringify!($group), "`. Resolve against current candidate before navigation or editing.")] $key,)* }
        /// Returns the declared widget requirement for `key`, including unrestricted controls.
        ///
        /// Resolving all initial widget fields uses the compiled channel and style requirements.
        /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
        const fn widget_requirement(key: FieldKey)->WidgetRequirement{
            match key { $(FieldKey::$key=>WidgetRequirement::$requirement,)* }
        }
        /// Returns the stable DOM suffix for `key` before ASCII lowercasing.
        ///
        /// The generated descriptors retain their numeric ownership in
        /// [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
        const fn field_slug(key:FieldKey)->&'static str{
            match key { $(FieldKey::$key=>stringify!($key),)* }
        }
        /// Ordered discovery rows; order also determines capped search result order.
        pub const DESCRIPTORS: &[Descriptor] = &[$(*descriptor_for(FieldKey::$key),)*];

        /// Returns the static metadata for `key`. Each variant is paired with its own row at expansion.
        ///
        /// Each generated descriptor maps back to its own key and label.
        /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
        const fn descriptor_for(key:FieldKey)->&'static Descriptor{
          match key {
            $(FieldKey::$key=>&Descriptor{key:FieldKey::$key,scope:Scope::$scope,workspace:Workspace::$workspace,group:GroupId::$group,label:$label,aliases:$aliases},)*
          }
        }
    };
}
/// Static discovery/navigation metadata; neither validation proof nor edit authority.
/// Read rows from [`Registry::descriptor`]. Only the registry constructs descriptors.
///
/// ```compile_fail,E0639
/// use dashboard_configurator::field_registry::{Descriptor, FieldKey, Registry};
/// let row = Registry::descriptor(FieldKey::BootView);
/// let forged = Descriptor {
///     label: "Other",
///     ..*row
/// };
/// assert_eq!(forged.label, "Other", "replacement row");
/// ```
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{Descriptor, FieldKey, Registry};
/// let descriptor: &Descriptor = Registry::descriptor(FieldKey::BootView);
/// assert_eq!(descriptor.key, FieldKey::BootView, "resolve row by key");
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Descriptor {
    /// Typed identity used by raw/semantic field mappings.
    pub key: FieldKey,
    /// Candidate objects to enumerate for this setting.
    pub scope: Scope,
    /// Workspace to activate before focusing the control.
    pub workspace: Workspace,
    /// Disclosure group to expand before focus.
    pub group: GroupId,
    /// Human-readable control description, never a CSS selector.
    pub label: &'static str,
    /// Additional case-insensitive substring search terms.
    pub aliases: &'static str,
}
registry! {
    BleEnabled, Root, Device, Ble, "Enable BLE prototype", "wireless adapter radio usb", Any;
    BleProfile, Root, Device, Ble, "BLE profile", "vlinker mc+ obdlink cx test peer", Any;
    BleAddress, Root, Device, Ble, "BLE peer address", "mac identity public random static", Any;
    BleAddressKind, Root, Device, Ble, "BLE address kind", "public random static pairing", Any;
    BleReconnect, Root, Device, Ble, "Reconnect automatically", "bluetooth ble", Any;
    BleConnectTimeout, Root, Device, Ble, "Connection timeout (ms)", "bluetooth ble deadline", Any;
    BleResponseTimeout, Root, Device, Ble, "Response timeout (ms)", "bluetooth ble deadline", Any;
    BlePollGap, Root, Device, Ble, "Minimum command gap (ms)", "bluetooth ble polling", Any;
    Orientation, Root, Device, Bindings, "Default screen orientation", "landscape portrait mounting flip rotation", Any;
    StatusOrientation, Root, Device, Bindings, "Boot info orientation", "startup system check inherit landscape portrait flip", Any;
    SplashOrientation, Root, Device, Bindings, "Splash orientation", "startup custom artwork inherit landscape portrait flip", Any;
    ViewOrientation, View, Views, Layout, "View orientation", "inherit landscape portrait mounting flip rotation", Any;
    BootView, Root, Views, Layout, "Boot view", "startup dashboard", Any;
    ViewName, View, Views, Layout, "View name", "dashboard title", Any;
    Label, Widget, Views, Layout, "Label", "widget name", Any;
    Span, Widget, Views, Layout, "Size", "span tile dimensions", Any;
    Column, Widget, Views, Layout, "Column", "placement position", Any;
    Row, Widget, Views, Layout, "Row", "placement position", Any;
    GaugeStyle, Widget, Views, Gauge, "Gauge style", "numeric circular dial horizontal vertical segmented", Scalar;
    GaugeMinimum, Widget, Views, Gauge, "Scale minimum", "gauge boost canonical range", Gauge;
    GaugeMaximum, Widget, Views, Gauge, "Scale maximum", "gauge boost canonical range", Gauge;
    GaugeExpand, Widget, Views, Gauge, "Expand with observed values", "gauge extrema", Gauge;
    Decimals, Widget, Views, Readout, "Decimal places", "precision", Any;
    Readout, Widget, Views, Readout, "Primary readout", "units boost psi bar kpa lambda afr celsius fahrenheit ignition cylinder numeric status ok ret", Any;
    Secondary, Widget, Views, Readout, "Secondary boost unit", "psi bar kpa companion", Secondary;
    Smoothing, Widget, Views, Readout, "Smoothing time (ms)", "current-value smoothing interpolation", Scalar;
    Graph, Widget, Views, HistoryStatistics, "History graph", "channel trend", History;
    Average, Widget, Views, HistoryStatistics, "Average", "statistics", Statistics;
    Extrema, Widget, Views, HistoryStatistics, "Minimum & maximum", "extrema statistics", Statistics;
    Trend, Widget, Views, HistoryStatistics, "Trend arrow", "history", History;
    GraphMode, Widget, Views, HistoryStatistics, "Graph range", "automatic fixed history", History;
    GraphMinimum, Widget, Views, HistoryStatistics, "Graph minimum", "history range", FixedGraph;
    GraphMaximum, Widget, Views, HistoryStatistics, "Graph maximum", "history range", FixedGraph;
    PeakMode, Widget, Views, Gauge, "Peak marker", "maximum minimum hold", Markers;
    PeakHold, Widget, Views, Gauge, "Peak hold (ms)", "duration", Markers;
    ReferenceMode, Widget, Views, Gauge, "Reference marker", "zero manual", Markers;
    Reference, Widget, Views, Gauge, "Manual reference (canonical units)", "gauge reference", Markers;
    BandMinimum, Band, Views, Gauge, "Band minimum", "gauge interval", Markers;
    BandMaximum, Band, Views, Gauge, "Band maximum", "gauge interval", Markers;
    BandLabel, Band, Views, Gauge, "Band label", "gauge text", BandLabels;
    BandColor, Band, Views, Gauge, "Band colour", "gauge color", Markers;
    WarningEnabled, Widget, Views, Warnings, "Enable warning", "alarm", Any;
    IgnitionWarningPresentation, Widget, Views, Warnings, "Ignition warning popup", "cylinder lines global retard shared message threshold", Ignition;
    WarningApplicability, Widget, Views, Warnings, "Applies to", "warning vehicle demo", Any;
    WarningMode, Widget, Views, Warnings, "Rule type", "warning high low outside inside lambda", Any;
    WarningTrigger, Widget, Views, Warnings, "Trigger", "warning threshold low", Any;
    WarningClear, Widget, Views, Warnings, "Clear", "warning hysteresis low", Any;
    WarningTriggerHigh, Widget, Views, Warnings, "Trigger high", "warning window", Window;
    WarningClearHigh, Widget, Views, Warnings, "Clear high", "warning window", Window;
    WarningLoad, Widget, Views, Warnings, "Minimum load (%)", "lambda warning context", Lambda;
    WarningOn, Widget, Views, Warnings, "On dwell (ms)", "warning activation time", Any;
    WarningOff, Widget, Views, Warnings, "Off dwell (ms)", "warning clear time", Any;
    WarningMessage, Widget, Views, Warnings, "Warning message", "alarm text", Any;
    WarningPriority, Widget, Views, Warnings, "Warning priority", "critical high normal low", Any;
    WarningLatch, Widget, Views, Warnings, "Latch until acknowledged and cleared", "warning latch", Any;
    WarningSnooze, Widget, Views, Warnings, "Acknowledgment snooze (seconds)", "warning attention", Any;
    ColorBackground, Widget, Views, Appearance, "Background", "colour color", Any;
    ColorBorder, Widget, Views, Appearance, "Border", "colour color", Any;
    ColorLabel, Widget, Views, Appearance, "Label colour", "color", Any;
    ColorValue, Widget, Views, Appearance, "Primary value", "colour color", Any;
    ColorSecondary, Widget, Views, Appearance, "Units / AFR", "colour color lambda", Any;
    ColorGraph, Widget, Views, Appearance, "History line", "colour color", Any;
    ColorGauge, Widget, Views, Appearance, "Gauge indicator", "colour color", Any;
    ColorTrack, Widget, Views, Appearance, "Gauge track", "colour color", Any;
    ColorTicks, Widget, Views, Appearance, "Scale labels / ticks", "colour color", Any;
    ColorAverage, Widget, Views, Appearance, "Average colour", "color", Any;
    ColorMinimum, Widget, Views, Appearance, "Minimum", "colour color", Any;
    ColorMaximum, Widget, Views, Appearance, "Maximum", "colour color", Any;
    ColorTrend, Widget, Views, Appearance, "Trend arrow colour", "color", Any;
    ColorPeak, Widget, Views, Appearance, "New peak", "colour color", Any;
    ColorWarningForeground, Widget, Views, Appearance, "Warning text", "colour color", Any;
    ColorWarningBackground, Widget, Views, Appearance, "Warning background", "colour color", Any;
    HistorySeconds, Channel, DataWarnings, Channels, "Channel-shared history (seconds)", "duration smoothing trend", Any;
    SourceDefinition, Channel, DataWarnings, Sources, "Source definition", "ecu decoder channel", Any;
    SourceRoute, Channel, DataWarnings, Sources, "Route", "physical deployment", Any;
    SourceRequest, Channel, DataWarnings, Sources, "Request ID", "physical ecu", Any;
    SourceResponse, Channel, DataWarnings, Sources, "Response ID", "physical ecu", Any;
    SourcePoll, Channel, DataWarnings, Sources, "Polling requested", "source acquisition", Any;
    SourcePeriod, Channel, DataWarnings, Sources, "Poll period (ms)", "polling rate", Any;
    SourceFreshness, Channel, DataWarnings, Sources, "Freshness limit (ms)", "stale source", Any;
    FuelMode, Root, DataWarnings, Fuel, "AFR scale", "lambda stoichiometry fuel", Any;
    FuelRatio, Root, DataWarnings, Fuel, "Stoichiometric ratio", "afr lambda gasoline", Any;
    FuelPercent, Root, DataWarnings, Fuel, "Ethanol content (%)", "blend fuel", Any;
    FuelBasis, Root, DataWarnings, Fuel, "Percentage basis", "volume mass ethanol", Any;
    FuelOrigin, Root, DataWarnings, Fuel, "Composition input", "measured assumed fuel", Any;
    FuelDensityMode, Root, DataWarnings, Fuel, "Density reference", "temperature fuel", Any;
    FuelTemperature, Root, DataWarnings, Fuel, "Reference temperature (\u{b0}C)", "fuel density", Any;
    FuelGasolineRatio, Root, DataWarnings, Fuel, "Gasoline ratio", "afr", Any;
    FuelEthanolRatio, Root, DataWarnings, Fuel, "Ethanol ratio", "afr", Any;
    FuelGasolineDensity, Root, DataWarnings, Fuel, "Gasoline kg/L", "density", Any;
    FuelEthanolDensity, Root, DataWarnings, Fuel, "Ethanol kg/L", "density", Any;
    WarningScope, Root, DataWarnings, CombinedWarnings, "Show warnings from", "scope", Any;
    WarningPresentation, Root, DataWarnings, CombinedWarnings, "Presentation", "warning cycle list", Any;
    WarningPage, Root, DataWarnings, CombinedWarnings, "Page interval (ms)", "warning dwell", Any;
    WarningForeground, Root, DataWarnings, CombinedWarnings, "Combined text", "warning color colour", Any;
    WarningBackground, Root, DataWarnings, CombinedWarnings, "Combined background", "warning color colour", Any;
    ControlDuration, Root, Device, Bindings, "Ordinary hold duration", "button timing recovery", Any;
    ControlTap, ButtonTap, Device, Bindings, "Tap", "button action", Any;
    ControlHold, ButtonHold, Device, Bindings, "Hold", "button action recovery", Any;
    EncoderRotation, Encoder, Device, Bindings, "Encoder rotation", "navigation", Any;
    EncoderClick, Encoder, Device, Bindings, "Encoder click", "action", Any;
    LedPattern, Led, Device, Indicator, "Pattern", "rgb indicator normal warning blink breathe", Any;
    LedColor, Led, Device, Indicator, "LED colour", "rgb color", Any;
    LedBrightness, Led, Device, Indicator, "LED brightness (%)", "rgb duty", Any;
    LedPeriod, Led, Device, Indicator, "LED period (ms)", "rgb blink breathe", Any;
    LedOnPercent, Led, Device, Indicator, "LED on-time (%)", "rgb blink duty", Any;
    ReducedMotion, Root, Device, Indicator, "Reduced motion", "smoothing breathe", Any;
    LedSync, Root, Device, Indicator, "Synchronize warning Blink with popup", "rgb sync", Any;
    LedFeedback, Root, Device, Indicator, "Indicate warnings during Dashboard feedback", "rgb policy", Any;
    LedDebug, Root, Device, Indicator, "Indicate warnings on Debug", "rgb policy", Any;
    LedLogs, Root, Device, Indicator, "Indicate warnings on Logs", "rgb policy", Any;
    LedBacklight, Root, Device, Indicator, "Allow warning indication with backlight off", "rgb policy", Any;
}

/// Candidate-position owner; numeric IDs are deliberately insufficient for malformed drafts.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::TargetOwner;
/// assert_eq!(
///     TargetOwner::View(1).display_label(),
///     "View [1]",
///     "zero-based index"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetOwner {
    /// Configuration-wide setting.
    Root,
    /// Candidate view position.
    View(
        /// Zero-based candidate view index, not its stored ID.
        usize,
    ),
    /// Candidate widget position.
    Widget(
        /// Zero-based candidate widget index, not its stored ID.
        usize,
    ),
    /// Fixed acquisition channel settings.
    Channel(
        /// Channel whose source/history controls are addressed.
        Channel,
    ),
    /// Band within a candidate widget.
    Band(
        /// Zero-based widget index.
        usize,
        /// Zero-based retained band index.
        u8,
    ),
    /// One RGB pattern.
    Led(
        /// True selects warning; false selects normal operation.
        bool,
    ),
    /// Physical button mapping on a control page.
    Button(
        /// Page whose mapping is edited.
        ControlPage,
        /// Physical button identity.
        ButtonId,
    ),
    /// Encoder mapping on a control page.
    Encoder(
        /// Page whose rotation/click binding is edited.
        ControlPage,
    ),
}
impl TargetOwner {
    /// Returns human context using zero-based object positions and one-based band numbers.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::TargetOwner;
    /// assert_eq!(
    ///     TargetOwner::Root.display_label(),
    ///     "Global settings",
    ///     "root context"
    /// );
    /// ```
    #[must_use = "use the human-readable owner label"]
    #[inline]
    pub fn display_label(self) -> String {
        match self {
            Self::Root => "Global settings".into(),
            Self::View(i) => format!("View [{i}]"),
            Self::Widget(i) => format!("Widget [{i}]"),
            Self::Channel(channel) => channel.label().into(),
            Self::Band(i, band) => format!("Widget [{i}] · band {}", usize::from(band) + 1),
            Self::Led(false) => "Normal operation".into(),
            Self::Led(true) => "Warning".into(),
            Self::Button(page, button) => format!("{} · {} button", page.label(), button.label()),
            Self::Encoder(page) => format!("{} · encoder", page.label()),
        }
    }

    /// Returns the enclosing inspection object; LED/control subowners share root authority.
    ///
    /// A fuel setting is inspected at the root rather than a widget position.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    const fn inspection(self) -> InspectionOwner {
        match self {
            Self::View(index) => InspectionOwner::View { index },
            Self::Widget(index) | Self::Band(index, _) => InspectionOwner::Widget { index },
            Self::Channel(channel) => InspectionOwner::Channel(channel),
            Self::Root | Self::Led(_) | Self::Button(..) | Self::Encoder(_) => InspectionOwner::Root,
        }
    }

    /// Returns a label-independent ASCII DOM prefix from numeric positions and enum indices.
    ///
    /// The fuel ratio target uses the root prefix without user labels.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    fn prefix(self) -> String {
        match self {
            Self::Root => "root".into(),
            Self::View(i) => format!("v-{i}"),
            Self::Widget(i) => format!("w-{i}"),
            Self::Channel(channel) => format!("c-{}", channel.index()),
            Self::Band(i, band) => format!("w-{i}-band-{band}"),
            Self::Led(w) => format!("led-{}", u8::from(w)),
            Self::Button(page, button) => format!("control-{}-button-{}", page.index(), button.index()),
            Self::Encoder(page) => format!("control-{}-encoder", page.index()),
        }
    }
}
/// Revision-bound inspection location, revalidated before focus or repair.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::field_registry::{FieldKey, FieldTarget, Registry, TargetOwner};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let target = Registry::target(&editor, FieldKey::ViewName, TargetOwner::View(0));
///     assert_eq!(
///         target.map(FieldTarget::key),
///         Ok(FieldKey::ViewName),
///         "captured key"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldTarget {
    /// Descriptor to resolve within the owner.
    key: FieldKey,
    /// Candidate position/subobject captured with the inspection authority.
    owner: TargetOwner,
    /// Editor-issued lineage and location proof; stale drafts invalidate it.
    inspection: InspectionTarget,
}
impl FieldTarget {
    /// Returns the captured descriptor identity without checking freshness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,FieldTarget};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if FieldTarget::key(field)==FieldKey::ViewName),"first view name");
    /// }
    /// ```
    #[must_use = "retain typed field identity"]
    #[inline]
    pub const fn key(self) -> FieldKey { self.key }

    /// Returns the captured candidate owner without checking freshness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,FieldTarget};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if FieldTarget::owner(field)==TargetOwner::View(0)),"first view name");
    /// }
    /// ```
    #[must_use = "identify the exact candidate owner"]
    #[inline]
    pub const fn owner(self) -> TargetOwner { self.owner }

    /// Returns the editor-issued inspection authority, which callers must revalidate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,FieldTarget};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if editor.inspect(FieldTarget::inspection(field)).is_ok_and(|location|location.view_index==Some(0))),"resolve captured view");
    /// }
    /// ```
    #[must_use = "keep the captured capability"]
    #[inline]
    pub const fn inspection(self) -> InspectionTarget { self.inspection }

    /// Returns the captured DOM identifier; this does not establish that its control still exists.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,FieldTarget};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if FieldTarget::dom_id(&field)=="studio-field-v-0-viewname"),"stable numeric owner");
    /// }
    /// ```
    #[must_use = "focus only the matching control"]
    #[inline]
    pub fn dom_id(&self) -> String { Registry::dom_id(self.key, self.owner) }
}
/// Whether the current variant renders an ordinary control; retained invalid values remain repairable.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::Capability;
/// assert_eq!(
///     Capability::Inactive("Requires a graph").reason(),
///     Some("Requires a graph"),
///     "retain explanation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Current style/mode supports the control.
    Active,
    /// Stored value is inactive, with an explanation for the inspector.
    Inactive(
        /// Static explanation; not a mutation prohibition for retained repairs.
        &'static str,
    ),
}
impl Capability {
    /// Returns whether the ordinary control applies to the current variant.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::Capability;
    /// assert!(
    ///     !Capability::Inactive("Needs history").is_active(),
    ///     "inactive controls"
    /// );
    /// ```
    #[must_use = "check applicability before editing"]
    #[inline]
    pub const fn is_active(self) -> bool { matches!(self, Self::Active) }

    /// Returns the inactivity explanation, or `None` for an active control.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::Capability;
    /// assert_eq!(Capability::Active.reason(), None, "ready");
    /// assert_eq!(
    ///     Capability::Inactive("No graph").reason(),
    ///     Some("No graph"),
    ///     "missing graph"
    /// );
    /// ```
    #[must_use = "explain unavailable controls"]
    #[inline]
    pub const fn reason(self) -> Option<&'static str> {
        match self {
            Self::Active => None,
            Self::Inactive(reason) => Some(reason),
        }
    }
}
/// Discovery or lineage failure; no editor state is mutated by registry operations.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{RegistryError, SearchQuery};
/// let mut query = SearchQuery::default();
/// assert_eq!(
///     query.set(&"x".repeat(129)),
///     Err(RegistryError::QueryTooLong),
///     "size limit"
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Copy)]
pub enum RegistryError {
    /// Query exceeds 128 UTF-8 bytes.
    QueryTooLong,
    /// Owner, scope, subindex or semantic field does not match an available control.
    Unavailable,
    /// Editor rejected inspection authority or candidate access.
    Editor(
        /// Underlying stale/location/admission failure.
        EditorError,
    ),
}
impl From<EditorError> for RegistryError {
    /// Returns `error` wrapped without changing its editor failure classification.
    ///
    /// A different editor rejects the captured fuel target as stale.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    #[inline]
    fn from(error: EditorError) -> Self { Self::Editor(error) }
}
/// Deterministic bounded result page; omitted matches are counted, not retained.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{Registry,SearchResults};
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert!(matches!(Registry::search(&editor,""),Ok(SearchResults{results,omitted}) if results.len()==40 && omitted>0),"bounded inventory");
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResults {
    /// First at most 40 matches in descriptor/owner enumeration order.
    pub results: Vec<FieldTarget>,
    /// Matching entries beyond the retained result cap.
    pub omitted: usize,
}
/// Retained query whose failed replacement leaves the previous text intact.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::SearchQuery;
/// let mut query = SearchQuery::default();
/// assert_eq!(query.set("fuel"), Ok(()), "search term");
/// assert_eq!(query.text(), "fuel", "retained text");
/// ```
#[derive(Default)]
pub struct SearchQuery(
    /// At most 128 UTF-8 bytes; default is empty.
    String,
);

impl fmt::Debug for SearchQuery {
    /// Write the query byte count without user text to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A private query contributes its length without printing the text.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("SearchQuery")
            .field("query_bytes", &self.0.len())
            .finish_non_exhaustive()
    }
}
impl SearchQuery {
    /// Returns the retained query without normalization.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::SearchQuery;
    /// assert_eq!(SearchQuery::default().text(), "", "empty search");
    /// ```
    #[must_use = "display the current text"]
    #[inline]
    pub fn text(&self) -> &str { &self.0 }

    /// Replaces the query with `text`; returns `QueryTooLong` above 128 UTF-8 bytes,
    /// preserving the old query on error.
    ///
    /// # Errors
    ///
    /// Rejects overlong query text before changing the current query.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{RegistryError, SearchQuery};
    /// let mut query = SearchQuery::default();
    /// assert_eq!(query.set("oil"), Ok(()), "accepted");
    /// assert_eq!(
    ///     query.set(&"x".repeat(129)),
    ///     Err(RegistryError::QueryTooLong),
    ///     "oversized"
    /// );
    /// assert_eq!(query.text(), "oil", "preserve query");
    /// ```
    #[inline]
    pub fn set(
        &mut self,
        text: &str,
    ) -> Result<(), RegistryError> {
        if text.len() > 128 {
            return Err(RegistryError::QueryTooLong);
        }
        self.0 = text.into();
        Ok(())
    }
}
/// One bounded validation/raw diagnostic with optional navigation authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, RawField};
/// use dashboard_configurator::field_registry::{ErrorTarget, Registry};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let invalid = editor.set_raw(
///         editor.field_token(),
///         RawField::ControlHoldMilliseconds,
///         "?".into(),
///     );
///     assert_eq!(invalid, Ok(editor.revision()), "store malformed timing");
///     let targets: Vec<ErrorTarget> = Registry::error_targets(&editor);
///     assert!(
///         targets.iter().any(|target| target.field.is_some()),
///         "retained input is repairable"
///     );
/// }
/// ```
#[derive(Clone, Debug)]
pub struct ErrorTarget {
    /// Exact read-only location when still representable by the editor.
    pub inspection: Option<InspectionTarget>,
    /// Editable field navigation when semantic/raw provenance maps to a known control.
    pub field: Option<FieldTarget>,
    /// Original JSON/list location, retained even without a control mapping.
    pub path: String,
    /// Diagnostic code or raw-parser error label.
    pub label: String,
}
/// Freshly resolved navigation destination and current variant capability.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,ResolvedField};
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
///     assert!(matches!(target.and_then(|field|Registry::resolve(&editor,field)),Ok(ResolvedField{workspace,group:_,dom_id:_,capability:_,inspection:_}) if workspace.id()=="views"),"destination panel");
/// }
/// ```
#[derive(Clone, Debug)]
pub struct ResolvedField {
    /// Workspace containing the control.
    pub workspace: Workspace,
    /// Disclosure group to expand.
    pub group: GroupId,
    /// Numeric owner prefix plus static descriptor suffix.
    pub dom_id: String,
    /// Whether the ordinary control applies; repairs may still be available.
    pub capability: Capability,
    /// Current candidate location and editability metadata.
    pub inspection: ResolvedInspection,
}
/// Stateless mapping between schema fields, candidate locations and browser controls.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// assert_eq!(
///     Registry::descriptors().first().map(|row| row.key),
///     Some(FieldKey::BleEnabled),
///     "registry order"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Registry;

/// Persistent control properties resolve their current DOM position on each
/// render. This is a display binding, never edit or inspection authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, RawField};
/// use dashboard_configurator::field_registry::FieldId;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let field = FieldId::Raw(RawField::ViewName(1));
///     assert_eq!(
///         field.resolve(&editor).as_deref(),
///         Ok("studio-field-v-0-viewname"),
///         "stable id to first position"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldId {
    /// Raw field whose stable object ID is looked up on each render.
    Raw(
        /// Parser field, including any stable widget/view ID.
        RawField,
    ),
    /// Typed widget control whose candidate position may change after reorder.
    Widget {
        /// Stored widget ID; duplicate or missing IDs do not resolve.
        id: u16,
        /// Descriptor required to have widget scope.
        key: FieldKey,
    },
}
impl FieldId {
    /// Returns the current DOM ID in `editor`; missing/duplicate owners, wrong scopes
    /// and absent bands return `Unavailable`. This supplies no editing authority.
    ///
    /// # Errors
    ///
    /// Rejects stale, missing or mismatched field identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// use dashboard_configurator::field_registry::{FieldId, RegistryError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let valid = FieldId::Raw(RawField::ViewName(1));
    ///     let absent = FieldId::Raw(RawField::ViewName(0));
    ///     assert_eq!(
    ///         valid.resolve(&editor).as_deref(),
    ///         Ok("studio-field-v-0-viewname"),
    ///         "valid binding"
    ///     );
    ///     assert_eq!(
    ///         absent.resolve(&editor),
    ///         Err(RegistryError::Unavailable),
    ///         "missing view"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn resolve(
        self,
        editor: &Editor,
    ) -> Result<String, RegistryError> {
        let (key, owner) = match self {
            Self::Raw(field) => {
                (
                    Registry::raw_key(field),
                    Registry::raw_owner(editor, field).ok_or(RegistryError::Unavailable)?,
                )
            }
            Self::Widget { id, key } => {
                if Registry::descriptor(key).scope != Scope::Widget {
                    return Err(RegistryError::Unavailable);
                }
                (
                    key,
                    Registry::raw_owner(editor, RawField::Widget(id, WidgetField::Label))
                        .ok_or(RegistryError::Unavailable)?,
                )
            }
        };
        if let TargetOwner::Band(index, band) = owner
            && Registry::candidate_widget(editor, index)
                .is_none_or(|widget| widget.advanced.bands().get(usize::from(band)).is_none())
        {
            return Err(RegistryError::Unavailable);
        }
        Ok(Registry::dom_id(key, owner))
    }

    /// Returns the companion preset-control ID in `editor`, propagating binding failures.
    ///
    /// # Errors
    ///
    /// Rejects a preset that cannot resolve to a current target.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// use dashboard_configurator::field_registry::{FieldId, RegistryError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let valid = FieldId::Raw(RawField::ViewName(1));
    ///     let absent = FieldId::Raw(RawField::ViewName(0));
    ///     assert_eq!(
    ///         valid.preset(&editor).as_deref(),
    ///         Ok("studio-field-v-0-viewname-preset"),
    ///         "valid binding"
    ///     );
    ///     assert_eq!(
    ///         absent.preset(&editor),
    ///         Err(RegistryError::Unavailable),
    ///         "missing view"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn preset(
        self,
        editor: &Editor,
    ) -> Result<String, RegistryError> {
        self.resolve(editor).map(|id| format!("{id}-preset"))
    }
}
impl Registry {
    /// Collect current report links without looking up a validation owner's ID.
    /// Unsupported fields retain their actual JSON/list provenance read-only.
    /// Returns links from `editor`'s JSON candidate report in preference to its visual
    /// draft report, or an empty list without either report; unresolved targets stay `None`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// use dashboard_configurator::field_registry::Registry;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let invalid = editor.set_raw(
    ///         editor.field_token(),
    ///         RawField::ControlHoldMilliseconds,
    ///         "?".into(),
    ///     );
    ///     assert_eq!(invalid, Ok(editor.revision()), "store malformed timing");
    ///     assert!(
    ///         !Registry::error_targets(&editor).is_empty(),
    ///         "malformed timing needs repair"
    ///     );
    /// }
    /// ```
    #[must_use = "route the reported issues"]
    #[inline]
    pub fn error_targets(editor: &Editor) -> Vec<ErrorTarget> {
        let visual = editor.diagnostic();
        let owned_report = visual.as_ref().map(Draft::validation_report);
        let source_report = editor
            .json_draft()
            .and_then(JsonDraft::report)
            .or(owned_report.as_ref());
        let Some(report) = source_report else {
            return Vec::new();
        };
        let mut links = Vec::new();
        for issue in &report.issues {
            let location = issue.location;
            let original = editor.inspection_target(location).ok();
            let owner = match (location.widget_index(), location.view_index(), location.channel_index()) {
                (Some(index), ..) => {
                    if let Field::BandMinimum(band)
                    | Field::BandMaximum(band)
                    | Field::BandOrder(band)
                    | Field::BandLabel(band)
                    | Field::BandColor(band) = location.field()
                    {
                        TargetOwner::Band(index, band)
                    } else {
                        TargetOwner::Widget(index)
                    }
                }
                (None, Some(index), _) => TargetOwner::View(index),
                (None, None, Some(index)) => {
                    let Some(&channel) = Channel::ALL.get(index) else {
                        links.push(ErrorTarget {
                            inspection: None,
                            field: None,
                            path: location.to_string(),
                            label: format!("{:?}", issue.error.code),
                        });
                        continue;
                    };
                    TargetOwner::Channel(channel)
                }
                (None, None, None) => {
                    if let Field::LedBrightness(warning) | Field::LedPeriod(warning) | Field::LedOnPercent(warning) =
                        location.field()
                    {
                        TargetOwner::Led(warning)
                    } else {
                        TargetOwner::Root
                    }
                }
            };
            let field = Self::validation_key(location.field()).and_then(|key| {
                editor
                    .raw_fields()
                    .iter()
                    .enumerate()
                    .find(|&(_, raw)| {
                        Self::raw_key(raw.field) == key && Self::raw_owner(editor, raw.field) == Some(owner)
                    })
                    .and_then(|(index, _)| Self::retained_raw_target(editor, index, owner).ok())
                    .or_else(|| Self::semantic_target(editor, location, key, owner).ok())
            });
            let inspection = field.map(FieldTarget::inspection).or(original);
            links.push(ErrorTarget {
                inspection,
                field,
                path: location.to_string(),
                label: format!("{:?}", issue.error.code),
            });
        }
        for raw in &report.raw_errors {
            let inspection = editor.raw_inspection_target(raw.raw_index).ok();
            let field = Self::raw_owner(editor, raw.field)
                .and_then(|owner| Self::retained_raw_target(editor, raw.raw_index, owner).ok());
            links.push(ErrorTarget {
                inspection,
                field,
                path: format!("Raw input {} · {:?}", raw.raw_index, raw.field),
                label: format!("{:?}", raw.error),
            });
        }
        links
    }

    /// Canvas layout/hits use the ordinary editing layout, independently of
    /// any read-only inspected object. Reducers still check mutation authority.
    /// Returns the first widget with `id` in `editor`'s editing layout, or `None` if absent.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::Registry;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(Registry::layout_widget(&editor, 0).is_none(), "missing ID");
    ///     assert!(
    ///         Registry::layout_widget(&editor, 1).is_some(),
    ///         "first widget"
    ///     );
    /// }
    /// ```
    #[must_use = "resolve the current layout target"]
    #[inline]
    pub fn layout_widget(
        editor: &Editor,
        id: u16,
    ) -> Option<Widget> {
        editor
            .editing_config()
            .widgets
            .iter()
            .find(|widget| widget.id == id)
            .cloned()
    }

    /// Synchronous read-only candidate access. A Config is data, never validation proof.
    /// Calls `read` with `editor`'s inspection candidate and returns its result unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::Registry;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Registry::with_candidate(&editor, |config| config.boot_view),
    ///         1,
    ///         "boot view"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn with_candidate<R, Read>(
        editor: &Editor,
        read: Read,
    ) -> R
    where
        Read: FnOnce(&Config) -> R,
    {
        editor.with_inspection_config(read)
    }

    /// Returns a target for retained raw row `index` in `editor` only when its current
    /// owner equals `owner`. Missing/mismatched rows or invalid inspection authority error.
    ///
    /// # Errors
    ///
    /// Rejects a missing raw entry or an unresolved control owner.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{Registry, RegistryError, TargetOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Registry::retained_raw_target(&editor, 0, TargetOwner::Root),
    ///         Err(RegistryError::Unavailable),
    ///         "no raw text"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn retained_raw_target(
        editor: &Editor,
        index: usize,
        owner: TargetOwner,
    ) -> Result<FieldTarget, RegistryError> {
        let raw = editor.raw_fields().get(index).ok_or(RegistryError::Unavailable)?;
        if Self::raw_owner(editor, raw.field) != Some(owner) {
            return Err(RegistryError::Unavailable);
        }
        let target = FieldTarget {
            key: Self::raw_key(raw.field),
            owner,
            inspection: editor.raw_inspection_target(index)?,
        };
        Self::resolve(editor, target).map(|_| target)
    }

    /// Returns a target for `location` in `editor` after checking its mapped `key`,
    /// exact `owner` indices and LED/band identity. Mismatches return `Unavailable`;
    /// editor inspection failures propagate without changing selection or drafts.
    ///
    /// # Errors
    ///
    /// Rejects stale or ambiguous validation locations.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::diagnostic::collect_candidate;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{FieldKey, Registry, RegistryError, TargetOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let mut config = default_config();
    ///     config.led.warning.brightness_percent = 101;
    ///     let report = collect_candidate(&config);
    ///     assert!(!report.issues.is_empty(), "invalid warning level");
    ///     if let Some(issue) = report.issues.first() {
    ///         assert_eq!(
    ///             Registry::semantic_target(
    ///                 &editor,
    ///                 issue.location,
    ///                 FieldKey::LedBrightness,
    ///                 TargetOwner::Led(false)
    ///             ),
    ///             Err(RegistryError::Unavailable),
    ///             "normal pattern is a different target"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn semantic_target(
        editor: &Editor,
        location: ValidationLocation,
        key: FieldKey,
        owner: TargetOwner,
    ) -> Result<FieldTarget, RegistryError> {
        if Self::validation_key(location.field()) != Some(key) {
            return Err(RegistryError::Unavailable);
        }
        let subowner_matches = match (owner, location.field()) {
            (
                TargetOwner::Led(actual),
                Field::LedBrightness(expected) | Field::LedPeriod(expected) | Field::LedOnPercent(expected),
            ) => actual == expected,
            (
                TargetOwner::Band(_, actual),
                Field::BandMinimum(expected)
                | Field::BandMaximum(expected)
                | Field::BandLabel(expected)
                | Field::BandColor(expected)
                | Field::BandOrder(expected),
            ) => actual == expected,
            (TargetOwner::Led(_) | TargetOwner::Band(..), _) => false,
            _ => true,
        };
        if !subowner_matches {
            return Err(RegistryError::Unavailable);
        }
        let target = FieldTarget {
            key,
            owner,
            inspection: editor.inspection_target(location)?,
        };
        let resolved = Self::resolve(editor, target)?;
        if match owner {
            TargetOwner::Widget(i) | TargetOwner::Band(i, _) => resolved.inspection.widget_index != Some(i),
            TargetOwner::View(i) => resolved.inspection.view_index != Some(i),
            TargetOwner::Channel(channel) => resolved.inspection.channel_index != Some(channel.index()),
            TargetOwner::Root | TargetOwner::Button(..) | TargetOwner::Led(_) | TargetOwner::Encoder(_) => {
                resolved.inspection.widget_index.is_some()
                    || resolved.inspection.view_index.is_some()
                    || resolved.inspection.channel_index.is_some()
            }
        } {
            return Err(RegistryError::Unavailable);
        }
        Ok(target)
    }

    /// Returns the representative control for validation `field`, or `None` when no
    /// editable mapping exists. Compound range/order errors focus their first boundary.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::Field;
    /// use dashboard_configurator::field_registry::{FieldKey, Registry};
    /// assert_eq!(
    ///     Registry::validation_key(Field::ViewName),
    ///     Some(FieldKey::ViewName),
    ///     "editable name"
    /// );
    /// assert_eq!(
    ///     Registry::validation_key(Field::Version),
    ///     None,
    ///     "no version field"
    /// );
    /// ```
    #[must_use = "map the validation issue to a control"]
    #[inline]
    pub const fn validation_key(field: Field) -> Option<FieldKey> {
        Some(match field {
            Field::BlePeer => FieldKey::BleAddress,
            Field::BleConnectTimeout => FieldKey::BleConnectTimeout,
            Field::BleResponseTimeout => FieldKey::BleResponseTimeout,
            Field::BlePollGap => FieldKey::BlePollGap,
            Field::BootView => FieldKey::BootView,
            Field::ViewName => FieldKey::ViewName,
            Field::Placement => FieldKey::Span,
            Field::Label => FieldKey::Label,
            Field::Decimals => FieldKey::Decimals,
            Field::Graph => FieldKey::Graph,
            Field::Average => FieldKey::Average,
            Field::Extrema => FieldKey::Extrema,
            Field::Trend => FieldKey::Trend,
            Field::GaugeKind => FieldKey::GaugeStyle,
            Field::WarningEnabled => FieldKey::WarningEnabled,
            Field::WarningApplicability => FieldKey::WarningApplicability,
            Field::IgnitionWarningPresentation => FieldKey::IgnitionWarningPresentation,
            Field::PeakMode => FieldKey::PeakMode,
            Field::ReferenceMode => FieldKey::ReferenceMode,
            Field::Readout | Field::Afr => FieldKey::Readout,
            Field::Secondary => FieldKey::Secondary,
            Field::Smoothing => FieldKey::Smoothing,
            Field::PeakHold => FieldKey::PeakHold,
            Field::Reference => FieldKey::Reference,
            Field::BandMinimum(_) | Field::BandOrder(_) => FieldKey::BandMinimum,
            Field::BandMaximum(_) => FieldKey::BandMaximum,
            Field::BandLabel(_) => FieldKey::BandLabel,
            Field::BandColor(_) => FieldKey::BandColor,
            Field::HistorySeconds(_) => FieldKey::HistorySeconds,
            Field::WarningTriggerHigh => FieldKey::WarningTriggerHigh,
            Field::WarningClearHigh => FieldKey::WarningClearHigh,
            Field::WarningSnooze => FieldKey::WarningSnooze,
            Field::LedBrightness(_) => FieldKey::LedBrightness,
            Field::LedPeriod(_) => FieldKey::LedPeriod,
            Field::LedOnPercent(_) => FieldKey::LedOnPercent,
            Field::GraphRange => FieldKey::GraphMinimum,
            Field::GaugeRange => FieldKey::GaugeMinimum,
            Field::Color(role) => Self::raw_key(RawField::Widget(0, WidgetField::Color(role))),
            Field::WarningColors => FieldKey::WarningForeground,
            Field::WarningMode => FieldKey::WarningMode,
            Field::WarningTrigger => FieldKey::WarningTrigger,
            Field::WarningClear => FieldKey::WarningClear,
            Field::WarningLoad => FieldKey::WarningLoad,
            Field::WarningOn => FieldKey::WarningOn,
            Field::WarningOff => FieldKey::WarningOff,
            Field::WarningMessage => FieldKey::WarningMessage,
            Field::WarningPage => FieldKey::WarningPage,
            Field::SourceDefinition | Field::SourceAccess | Field::SourceDecoder | Field::SourceEvidence => {
                FieldKey::SourceDefinition
            }
            Field::SourceRoute => FieldKey::SourceRoute,
            Field::SourcePoll => FieldKey::SourcePoll,
            Field::SourceFreshness => FieldKey::SourceFreshness,
            Field::FuelRatio => FieldKey::FuelRatio,
            Field::FuelPercent => FieldKey::FuelPercent,
            Field::FuelGasolineRatio => FieldKey::FuelGasolineRatio,
            Field::FuelEthanolRatio => FieldKey::FuelEthanolRatio,
            Field::FuelGasolineDensity => FieldKey::FuelGasolineDensity,
            Field::FuelEthanolDensity => FieldKey::FuelEthanolDensity,
            Field::FuelReference => FieldKey::FuelTemperature,
            Field::Controls(ControlError::HoldDuration) => FieldKey::ControlDuration,
            Field::Controls(_)
            | Field::Version
            | Field::CatalogueVersion
            | Field::Views
            | Field::ViewId
            | Field::WidgetId
            | Field::WidgetView
            | Field::BandCount
            | Field::WarningAcknowledge => return None,
        })
    }

    /// Returns a clone at zero-based `index` in `editor`'s inspection candidate,
    /// or `None` when absent; malformed candidate values are intentionally retained.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::Registry;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(
    ///         Registry::candidate_widget(&editor, usize::MAX).is_none(),
    ///         "index out of range"
    ///     );
    /// }
    /// ```
    #[must_use = "use the inspected widget"]
    #[inline]
    pub fn candidate_widget(
        editor: &Editor,
        index: usize,
    ) -> Option<Widget> {
        editor.with_inspection_config(|config| config.widgets.get(index).cloned())
    }

    /// Returns the stored ID at candidate view `index` in `editor`, or `None` if absent.
    /// The returned ID need not be unique in an invalid candidate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::Registry;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Registry::candidate_view_id(&editor, 0),
    ///         Some(1),
    ///         "first view"
    ///     );
    ///     assert_eq!(
    ///         Registry::candidate_view_id(&editor, usize::MAX),
    ///         None,
    ///         "invalid index"
    ///     );
    /// }
    /// ```
    #[must_use = "use the inspected view identity"]
    #[inline]
    pub fn candidate_view_id(
        editor: &Editor,
        index: usize,
    ) -> Option<u8> {
        editor.with_inspection_config(|config| config.views.get(index).map(|view| view.id))
    }

    /// Returns every descriptor in deterministic registry declaration order.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{FieldKey, Registry};
    /// assert!(
    ///     Registry::descriptors()
    ///         .iter()
    ///         .any(|row| row.key == FieldKey::BootView),
    ///     "discover boot view"
    /// );
    /// ```
    #[must_use = "retain descriptor order"]
    #[inline]
    pub const fn descriptors() -> &'static [Descriptor] { DESCRIPTORS }

    /// Returns the unique row for `key` from the same declaration as the ordered inventory.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{FieldKey, Registry, Scope};
    /// assert_eq!(
    ///     Registry::descriptor(FieldKey::BandColor).scope,
    ///     Scope::Band,
    ///     "one target per band"
    /// );
    /// ```
    #[must_use = "use the metadata for this key"]
    #[inline]
    pub const fn descriptor(key: FieldKey) -> &'static Descriptor { descriptor_for(key) }

    /// Returns the ASCII DOM identifier for `key` and numeric `owner`, without checking
    /// scope, candidate existence or control activity; labels never become selectors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{FieldKey, Registry, TargetOwner};
    /// assert_eq!(
    ///     Registry::dom_id(FieldKey::Label, TargetOwner::Widget(2)),
    ///     "studio-field-w-2-label",
    ///     "position in ID"
    /// );
    /// ```
    #[must_use = "focus only the matching control"]
    #[inline]
    pub fn dom_id(
        key: FieldKey,
        owner: TargetOwner,
    ) -> String {
        format!(
            "studio-field-{}-{}",
            owner.prefix(),
            field_slug(key).to_ascii_lowercase()
        )
    }

    /// Returns fresh inspection authority for `key` at `owner` in `editor`, or errors
    /// for inaccessible objects, mismatched scope, absent bands or the reserved Y hold.
    ///
    /// # Errors
    ///
    /// Rejects owner mismatches and invalid or unavailable inspection targets.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{FieldKey, Registry, RegistryError, TargetOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Registry::target(&editor, FieldKey::ViewName, TargetOwner::Root),
    ///         Err(RegistryError::Unavailable),
    ///         "wrong owner scope"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn target(
        editor: &Editor,
        key: FieldKey,
        owner: TargetOwner,
    ) -> Result<FieldTarget, RegistryError> {
        let target = FieldTarget {
            key,
            owner,
            inspection: editor.object_inspection_target(owner.inspection())?,
        };
        Self::resolve(editor, target).map(|_| target)
    }

    /// Calls `visit` for each descriptor/owner in `config`, retaining duplicate object
    /// IDs by position and excluding Y hold. Work follows schema-bounded object/band counts.
    ///
    /// Enumerating the default configuration returns more rows than the search cap.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    fn visit(
        config: &Config,
        mut visit: impl FnMut(&Descriptor, TargetOwner),
    ) {
        for descriptor in DESCRIPTORS {
            match descriptor.scope {
                Scope::Root => visit(descriptor, TargetOwner::Root),
                Scope::View => {
                    for i in 0..config.views.len() {
                        visit(descriptor, TargetOwner::View(i));
                    }
                }
                Scope::Widget => {
                    for i in 0..config.widgets.len() {
                        visit(descriptor, TargetOwner::Widget(i));
                    }
                }
                Scope::Channel => {
                    for channel in Channel::ALL {
                        visit(descriptor, TargetOwner::Channel(channel));
                    }
                }
                Scope::Band => {
                    for (i, w) in config.widgets.iter().enumerate() {
                        for (band, _) in (0..=u8::MAX).zip(w.advanced.bands()) {
                            visit(descriptor, TargetOwner::Band(i, band));
                        }
                    }
                }
                Scope::Led => {
                    for warning in [false, true] {
                        visit(descriptor, TargetOwner::Led(warning));
                    }
                }
                Scope::ButtonTap | Scope::ButtonHold => {
                    for page in ControlPage::ALL {
                        for button in ButtonId::ALL {
                            if descriptor.scope == Scope::ButtonTap || button != ButtonId::YGp15 {
                                visit(descriptor, TargetOwner::Button(page, button));
                            }
                        }
                    }
                }
                Scope::Encoder => {
                    for page in ControlPage::ALL {
                        visit(descriptor, TargetOwner::Encoder(page));
                    }
                }
            }
        }
    }

    /// Returns all current targets in `editor` in declaration/owner order. Any resolution
    /// failure discards the accumulated vector and returns the last observed error.
    ///
    /// # Errors
    ///
    /// Propagates a field resolution failure without publishing a partial list.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{Registry, RegistryError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let rows = Registry::targets(&editor);
    ///     assert_ne!(
    ///         rows,
    ///         Err(RegistryError::Unavailable),
    ///         "all initial owners resolve"
    ///     );
    ///     assert!(
    ///         rows.is_ok_and(|targets| targets.len() > 40),
    ///         "inventory exceeds search window"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn targets(editor: &Editor) -> Result<Vec<FieldTarget>, RegistryError> {
        editor.with_inspection_config(|config| {
            let mut result = Vec::new();
            let mut error = None;
            Self::visit(config, |descriptor, owner| {
                match Self::target(editor, descriptor.key, owner) {
                    Ok(target) => result.push(target),
                    Err(failure) => error = Some(failure),
                }
            });
            error.map_or(Ok(result), Err)
        })
    }

    /// Returns at most 40 matches plus an exact omitted count for `query` in `editor`.
    /// All lowercased whitespace tokens must occur in label/alias/object context; an empty
    /// query matches everything. Rejects over 128 UTF-8 bytes and propagates target failures.
    ///
    /// # Errors
    ///
    /// Rejects oversized input or an unresolved matching target.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{Registry, RegistryError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(
    ///         matches!(
    ///             Registry::search(&editor, &"x".repeat(129)),
    ///             Err(RegistryError::QueryTooLong)
    ///         ),
    ///         "query too long"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn search(
        editor: &Editor,
        query: &str,
    ) -> Result<SearchResults, RegistryError> {
        if query.len() > 128 {
            return Err(RegistryError::QueryTooLong);
        }
        let normalized = query.to_lowercase();
        let tokens = normalized.split_whitespace().collect::<Vec<_>>();
        editor.with_inspection_config(|config| {
            let mut results = Vec::new();
            let mut omitted = 0_usize;
            let mut error = None;
            Self::visit(config, |descriptor, owner| {
                let label = match owner {
                    TargetOwner::Widget(i) | TargetOwner::Band(i, _) => {
                        let Some(widget) = config.widgets.get(i) else {
                            error = Some(RegistryError::Unavailable);
                            return;
                        };
                        format!("{} {}", widget.label, widget.channel.label())
                    }
                    TargetOwner::View(i) => {
                        let Some(view) = config.views.get(i) else {
                            error = Some(RegistryError::Unavailable);
                            return;
                        };
                        view.name.to_string()
                    }
                    TargetOwner::Channel(channel) => channel.label().into(),
                    TargetOwner::Root | TargetOwner::Button(..) | TargetOwner::Led(_) | TargetOwner::Encoder(_) => {
                        String::new()
                    }
                };
                let hay = format!("{} {} {label}", descriptor.label, descriptor.aliases).to_lowercase();
                if tokens.iter().all(|token| hay.contains(token)) {
                    if results.len() < 40 {
                        match Self::target(editor, descriptor.key, owner) {
                            Ok(target) => results.push(target),
                            Err(failure) => error = Some(failure),
                        }
                    } else {
                        omitted = omitted.strict_add(1);
                    }
                }
            });
            error.map_or(Ok(SearchResults { results, omitted }), Err)
        })
    }

    /// Returns current human context for `target` in `editor` after revalidating its
    /// lineage/scope. Stale or unavailable targets error before candidate indexing.
    ///
    /// # Errors
    ///
    /// Rejects a target that no longer resolves to the current candidate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,RegistryError};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(editor), Ok(other)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), other.stamp(), "distinct owners");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if matches!(Registry::search_context(&other,field),Err(RegistryError::Editor(_)))),"cannot use another editor's target");
    /// }
    /// ```
    #[inline]
    pub fn search_context(
        editor: &Editor,
        target: FieldTarget,
    ) -> Result<String, RegistryError> {
        Self::resolve(editor, target).map(|_| ())?;
        editor.with_inspection_config(|config| {
            let label = match target.owner {
                TargetOwner::Widget(i) | TargetOwner::Band(i, _) => {
                    let widget = config.widgets.get(i).ok_or(RegistryError::Unavailable)?;
                    format!("Widget [{i}] {} \u{b7} view {}", widget.label, widget.view)
                }
                TargetOwner::View(i) => {
                    format!(
                        "View [{i}] {}",
                        config.views.get(i).ok_or(RegistryError::Unavailable)?.name
                    )
                }
                TargetOwner::Root
                | TargetOwner::Button(..)
                | TargetOwner::Led(_)
                | TargetOwner::Encoder(_)
                | TargetOwner::Channel(_) => target.owner.display_label(),
            };
            Ok(label)
        })
    }

    /// Returns current navigation/capability metadata for `target` in `editor`.
    /// Rejects stale authority, owner/scope mismatch, absent bands and reserved Y holds;
    /// inactive fields resolve with a reason and do not grant edit permission.
    ///
    /// # Errors
    ///
    /// Rejects stale, missing or mismatched field identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::field_registry::{Registry,FieldKey,TargetOwner,RegistryError};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(editor), Ok(other)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), other.stamp(), "distinct owners");
    ///     let target=Registry::target(&editor,FieldKey::ViewName,TargetOwner::View(0));
    ///     assert!(matches!(target,Ok(field) if matches!(Registry::resolve(&other,field),Err(RegistryError::Editor(_)))),"cannot use another editor's target");
    /// }
    /// ```
    #[inline]
    pub fn resolve(
        editor: &Editor,
        target: FieldTarget,
    ) -> Result<ResolvedField, RegistryError> {
        let inspection = editor.inspect(target.inspection)?;
        let descriptor = Self::descriptor(target.key);
        let capability = editor.with_inspection_config(|config| -> Result<Capability, RegistryError> {
            let scope = match target.owner {
                TargetOwner::Root => Scope::Root,
                TargetOwner::View(_) => Scope::View,
                TargetOwner::Widget(_) => Scope::Widget,
                TargetOwner::Channel(_) => Scope::Channel,
                TargetOwner::Band(i, band) => {
                    if config
                        .widgets
                        .get(i)
                        .and_then(|w| w.advanced.bands().get(usize::from(band)))
                        .is_none()
                    {
                        return Err(RegistryError::Unavailable);
                    }
                    Scope::Band
                }
                TargetOwner::Led(_) => Scope::Led,
                TargetOwner::Button(_, button) => {
                    if !matches!(descriptor.scope, Scope::ButtonTap | Scope::ButtonHold)
                        || (descriptor.scope == Scope::ButtonHold && button == ButtonId::YGp15)
                    {
                        return Err(RegistryError::Unavailable);
                    }
                    descriptor.scope
                }
                TargetOwner::Encoder(_) => Scope::Encoder,
            };
            if scope != descriptor.scope {
                return Err(RegistryError::Unavailable);
            }
            Ok(match target.owner {
                TargetOwner::Widget(i) | TargetOwner::Band(i, _) => {
                    Self::widget_capability(target.key, config.widgets.get(i).ok_or(RegistryError::Unavailable)?)
                }
                TargetOwner::Channel(channel) => {
                    let source = config.sources.get(channel.index()).ok_or(RegistryError::Unavailable)?;
                    if matches!(target.key, FieldKey::SourceRequest | FieldKey::SourceResponse)
                        && !matches!(
                            source.route,
                            Route::Physical11 {
                                request: _,
                                response: _
                            }
                        )
                    {
                        Capability::Inactive("Choose an explicit physical route to edit request and response IDs")
                    } else if target.key == FieldKey::SourcePeriod && matches!(source.poll, Poll::Off) {
                        Capability::Inactive("Enable polling to edit its period")
                    } else {
                        Capability::Active
                    }
                }
                TargetOwner::Root => Self::root_capability(config, target.key),
                TargetOwner::Led(w) => {
                    let pattern = if w { config.led.warning } else { config.led.normal };
                    if (target.key == FieldKey::LedPeriod
                        && (matches!(pattern.kind, LedPatternKind::Off | LedPatternKind::Solid)
                            || (w && pattern.kind == LedPatternKind::Blink && config.led.sync_warning_blink)))
                        || (target.key == FieldKey::LedOnPercent
                            && (pattern.kind != LedPatternKind::Blink || (w && config.led.sync_warning_blink)))
                    {
                        Capability::Inactive("Stored timing is inactive for this pattern or synchronized Blink")
                    } else {
                        Capability::Active
                    }
                }
                TargetOwner::View(_) | TargetOwner::Button(..) | TargetOwner::Encoder(_) => Capability::Active,
            })
        })?;
        Ok(ResolvedField {
            workspace: descriptor.workspace,
            group: descriptor.group,
            dom_id: target.dom_id(),
            capability,
            inspection,
        })
    }

    /// Returns the applicability of root control `key` for the declared fuel model in `config`.
    ///
    /// The default model does not expose a manual fuel ratio.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/field_registry.rs).
    fn root_capability(
        config: &Config,
        key: FieldKey,
    ) -> Capability {
        let blend = matches!(
            config.fuel,
            Fuel::MassBlend { inputs: _, origin: _ } | Fuel::VolumeBlend { inputs: _, origin: _ }
        );
        let active = if key == FieldKey::FuelRatio {
            matches!(config.fuel, Fuel::Stoichiometric { ratio: _ })
        } else if key == FieldKey::FuelTemperature {
            matches!(
                config.fuel,
                Fuel::MassBlend {
                    inputs: BlendInputs {
                        density_reference: DensityReference::CommonCelsius(_),
                        percent: _,
                        gasoline_stoich: _,
                        ethanol_stoich: _,
                        gasoline_density: _,
                        ethanol_density: _
                    },
                    origin: _
                } | Fuel::VolumeBlend {
                    inputs: BlendInputs {
                        density_reference: DensityReference::CommonCelsius(_),
                        percent: _,
                        gasoline_stoich: _,
                        ethanol_stoich: _,
                        gasoline_density: _,
                        ethanol_density: _
                    },
                    origin: _
                }
            )
        } else {
            blend
                || !matches!(
                    key,
                    FieldKey::FuelPercent
                        | FieldKey::FuelBasis
                        | FieldKey::FuelOrigin
                        | FieldKey::FuelDensityMode
                        | FieldKey::FuelGasolineRatio
                        | FieldKey::FuelEthanolRatio
                        | FieldKey::FuelGasolineDensity
                        | FieldKey::FuelEthanolDensity
                )
        };
        if active {
            Capability::Active
        } else {
            Capability::Inactive("Choose the applicable Fuel & AFR mode to edit this field")
        }
    }

    /// Returns whether `key` has an ordinary control for widget `w`'s channel, style,
    /// span and option variants. Inactivity does not prevent repair of retained raw errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::field_registry::{FieldKey, Registry};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let first = Registry::candidate_widget(&editor, 0);
    ///     assert!(
    ///         first.is_some_and(|widget| {
    ///             Registry::widget_capability(FieldKey::Label, &widget).is_active()
    ///         }),
    ///         "default label control"
    ///     );
    /// }
    /// ```
    #[must_use = "respect widget-specific editing limits"]
    #[inline]
    pub fn widget_capability(
        key: FieldKey,
        w: &Widget,
    ) -> Capability {
        let capabilities = w.capabilities();
        let scalar = w.channel.scalar().is_some();
        let active = match widget_requirement(key) {
            WidgetRequirement::Any => true,
            WidgetRequirement::Scalar => scalar,
            WidgetRequirement::Ignition => !scalar,
            WidgetRequirement::Gauge => !w.gauge.kind.is_numeric(),
            WidgetRequirement::History => capabilities.history,
            WidgetRequirement::FixedGraph => {
                capabilities.history && matches!(w.display.graph_range, GraphRange::Fixed { min: _, max: _ })
            }
            WidgetRequirement::Statistics => capabilities.statistics,
            WidgetRequirement::Markers => capabilities.markers(),
            WidgetRequirement::BandLabels => capabilities.band_labels(),
            WidgetRequirement::Secondary => w.channel == WidgetChannel::Boost && capabilities.secondary,
            WidgetRequirement::Lambda => w.channel == WidgetChannel::Lambda,
            WidgetRequirement::Window => matches!(w.warning.mode, LimitMode::OutsideWindow | LimitMode::InsideWindow),
        };
        if active {
            Capability::Active
        } else if matches!(
            key,
            FieldKey::GaugeMinimum | FieldKey::GaugeMaximum | FieldKey::GaugeExpand
        ) {
            Capability::Inactive("Numeric style does not draw a gauge scale; retained invalid values remain repairable")
        } else {
            Capability::Inactive(
                "Stored setting is inactive for this channel, style or size; retained invalid values remain repairable",
            )
        }
    }

    /// Returns the descriptor for parser `raw`, discarding its object/band identity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::RawField;
    /// use dashboard_configurator::field_registry::{FieldKey, Registry};
    /// assert_eq!(
    ///     Registry::raw_key(RawField::ViewName(7)),
    ///     FieldKey::ViewName,
    ///     "field independent of ID"
    /// );
    /// ```
    #[must_use = "identify the exact pending control"]
    #[inline]
    pub const fn raw_key(raw: RawField) -> FieldKey {
        match raw {
            RawField::Ble(field) => {
                match field {
                    BleField::Address => FieldKey::BleAddress,
                    BleField::ConnectTimeout => FieldKey::BleConnectTimeout,
                    BleField::ResponseTimeout => FieldKey::BleResponseTimeout,
                    BleField::PollGap => FieldKey::BlePollGap,
                }
            }
            RawField::ViewName(_) => FieldKey::ViewName,
            RawField::ControlHoldMilliseconds => FieldKey::ControlDuration,
            RawField::HistorySeconds(_) => FieldKey::HistorySeconds,
            RawField::WarningPageMilliseconds => FieldKey::WarningPage,
            RawField::WarningColor { foreground: true } => FieldKey::WarningForeground,
            RawField::WarningColor { foreground: false } => FieldKey::WarningBackground,
            RawField::Led { field, warning: _ } => {
                match field {
                    LedField::Color => FieldKey::LedColor,
                    LedField::Brightness => FieldKey::LedBrightness,
                    LedField::Period => FieldKey::LedPeriod,
                    LedField::OnPercent => FieldKey::LedOnPercent,
                }
            }
            RawField::Source(_, property) => {
                match property {
                    SourceField::Request => FieldKey::SourceRequest,
                    SourceField::Response => FieldKey::SourceResponse,
                    SourceField::PollMilliseconds => FieldKey::SourcePeriod,
                    SourceField::FreshnessMilliseconds => FieldKey::SourceFreshness,
                }
            }
            RawField::Fuel(property) => {
                match property {
                    FuelField::Ratio => FieldKey::FuelRatio,
                    FuelField::Percent => FieldKey::FuelPercent,
                    FuelField::GasolineRatio => FieldKey::FuelGasolineRatio,
                    FuelField::EthanolRatio => FieldKey::FuelEthanolRatio,
                    FuelField::GasolineDensity => FieldKey::FuelGasolineDensity,
                    FuelField::EthanolDensity => FieldKey::FuelEthanolDensity,
                    FuelField::ReferenceCelsius => FieldKey::FuelTemperature,
                }
            }
            RawField::Widget(_, property) => {
                match property {
                    WidgetField::Label => FieldKey::Label,
                    WidgetField::Decimals => FieldKey::Decimals,
                    WidgetField::GraphMinimum => FieldKey::GraphMinimum,
                    WidgetField::GraphMaximum => FieldKey::GraphMaximum,
                    WidgetField::GaugeMinimum => FieldKey::GaugeMinimum,
                    WidgetField::GaugeMaximum => FieldKey::GaugeMaximum,
                    WidgetField::Color(role) => {
                        match role {
                            ColorRole::Background => FieldKey::ColorBackground,
                            ColorRole::Border => FieldKey::ColorBorder,
                            ColorRole::Label => FieldKey::ColorLabel,
                            ColorRole::Value => FieldKey::ColorValue,
                            ColorRole::Secondary => FieldKey::ColorSecondary,
                            ColorRole::Graph => FieldKey::ColorGraph,
                            ColorRole::Gauge => FieldKey::ColorGauge,
                            ColorRole::Track => FieldKey::ColorTrack,
                            ColorRole::Ticks => FieldKey::ColorTicks,
                            ColorRole::Average => FieldKey::ColorAverage,
                            ColorRole::Minimum => FieldKey::ColorMinimum,
                            ColorRole::Maximum => FieldKey::ColorMaximum,
                            ColorRole::Trend => FieldKey::ColorTrend,
                            ColorRole::Peak => FieldKey::ColorPeak,
                            ColorRole::WarningForeground => FieldKey::ColorWarningForeground,
                            ColorRole::WarningBackground => FieldKey::ColorWarningBackground,
                        }
                    }
                    WidgetField::WarningMessage => FieldKey::WarningMessage,
                    WidgetField::WarningTrigger => FieldKey::WarningTrigger,
                    WidgetField::WarningClear => FieldKey::WarningClear,
                    WidgetField::WarningLoad => FieldKey::WarningLoad,
                    WidgetField::WarningOn => FieldKey::WarningOn,
                    WidgetField::WarningOff => FieldKey::WarningOff,
                    WidgetField::SmoothingMilliseconds => FieldKey::Smoothing,
                    WidgetField::PeakHoldMilliseconds => FieldKey::PeakHold,
                    WidgetField::Reference => FieldKey::Reference,
                    WidgetField::BandMinimum(_) => FieldKey::BandMinimum,
                    WidgetField::BandMaximum(_) => FieldKey::BandMaximum,
                    WidgetField::BandLabel(_) => FieldKey::BandLabel,
                    WidgetField::BandColor(_) => FieldKey::BandColor,
                    WidgetField::WarningTriggerHigh => FieldKey::WarningTriggerHigh,
                    WidgetField::WarningClearHigh => FieldKey::WarningClearHigh,
                    WidgetField::WarningSnoozeSeconds => FieldKey::WarningSnooze,
                }
            }
        }
    }

    /// Returns the candidate owner of raw `field` in `editor`; missing or duplicate
    /// widget/view IDs yield `None`. Band indices are carried here, checked by resolution.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// use dashboard_configurator::field_registry::{Registry, TargetOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Registry::raw_owner(&editor, RawField::ViewName(1)),
    ///         Some(TargetOwner::View(0)),
    ///         "first view"
    ///     );
    ///     assert_eq!(
    ///         Registry::raw_owner(&editor, RawField::ViewName(0)),
    ///         None,
    ///         "missing ID"
    ///     );
    /// }
    /// ```
    #[must_use = "resolve the draft owner before navigating"]
    #[inline]
    pub fn raw_owner(
        editor: &Editor,
        field: RawField,
    ) -> Option<TargetOwner> {
        editor.with_inspection_config(|config| {
            Some(match field {
                RawField::Widget(id, property) => {
                    let mut indices = config.widgets.iter().enumerate().filter(|&(_, w)| w.id == id);
                    let (i, _) = indices.next()?;
                    if indices.next().is_some() {
                        return None;
                    }
                    if let WidgetField::BandMinimum(band)
                    | WidgetField::BandMaximum(band)
                    | WidgetField::BandLabel(band)
                    | WidgetField::BandColor(band) = property
                    {
                        TargetOwner::Band(i, band)
                    } else {
                        TargetOwner::Widget(i)
                    }
                }
                RawField::ViewName(id) => {
                    let mut indices = config.views.iter().enumerate().filter(|&(_, view)| view.id == id);
                    let (i, _) = indices.next()?;
                    if indices.next().is_some() {
                        return None;
                    }
                    TargetOwner::View(i)
                }
                RawField::Source(channel, _) | RawField::HistorySeconds(channel) => TargetOwner::Channel(channel),
                RawField::Led { warning, field: _ } => TargetOwner::Led(warning),
                RawField::Ble(_)
                | RawField::ControlHoldMilliseconds
                | RawField::Fuel(_)
                | RawField::WarningPageMilliseconds
                | RawField::WarningColor { foreground: _ } => TargetOwner::Root,
            })
        })
    }
}

#[cfg(test)]
/// Checks keys, metadata, query privacy and current-owner resolution together.
mod tests {
    use super::{Editor, FieldKey, Registry, RegistryError, SearchQuery, TargetOwner};
    use crate::editor::EditorError;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Returns unit after resolving every declared descriptor and a default fuel control.
    ///
    /// # Errors
    ///
    /// Reports metadata drift, a stale target accepted, missing disclosure context or exposed query text.
    #[test]
    fn registry_inventory_preserves_numeric_owners() -> Result<(), String> {
        let editor = Editor::try_default().checked()?;
        let mut query = SearchQuery::default();
        query.set("private term").checked()?;
        check!(!format!("{query:?}").contains("private term"));
        for row in Registry::descriptors() {
            let selected = Registry::descriptor(row.key);
            check_eq!(selected.label, row.label);
            check_eq!(selected.key, row.key);
            check_eq!(selected.scope, row.scope);
        }
        let all = Registry::targets(&editor).checked()?;
        check!(all.len() > 40);
        let target = Registry::target(&editor, FieldKey::FuelRatio, TargetOwner::Root).checked()?;
        check_eq!(target.dom_id(), "studio-field-root-fuelratio");
        check!(!Registry::resolve(&editor, target).checked()?.capability.is_active());
        check!(matches!(
            Registry::resolve(&Editor::try_default().checked()?, target),
            Err(RegistryError::Editor(EditorError::StaleToken))
        ));
        Ok(())
    }
}
