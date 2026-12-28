//! Frozen host-only v3 wire contract, including its action and rule vocabularies.
use serde::{Deserialize, Serialize};

use super::legacy::{
    LegacyView,
    OldDisplayOptions,
    OldGauge,
    OldWarningPresentation,
    OldWarningSettings,
    upgrade_views,
};
use crate::{
    AdvancedDisplay,
    BleSettings,
    ButtonBinding,
    Channel,
    ChannelSource,
    Config,
    ConfigError,
    ControlAction,
    ControlMap,
    Fuel,
    LedSettings,
    MAX_VIEWS,
    MAX_WIDGETS,
    Orientation,
    Placement,
    RotationAction,
    ScreenBindings,
    VERSION,
    ValidatedConfig,
    WarningColors,
    Widget,
    WidgetColors,
    validate,
};

/// Version-three field order, including pre-advanced widgets and pre-acknowledgment controls.
/// Deserialization alone does not admit the configuration; consume it with `upgrade`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LegacyConfigV3 {
    /// Historical schema number; upgrade rejects a value different from this frozen container version.
    version: u16,
    /// Documentary catalogue revision, retained for current semantic admission.
    catalogue_version: u16,
    /// Initial view ID, retained without reindexing.
    boot_view: u8,
    /// Bounded historical view list; order and IDs survive migration.
    views: heapless::Vec<LegacyView, MAX_VIEWS>,
    /// Bounded historical widget list; migration never drops an instance to gain capacity.
    widgets: heapless::Vec<LegacyWidgetV3, MAX_WIDGETS>,
    /// Eight channel-indexed documentary source selections, retained for current validation.
    sources: [ChannelSource; 8],
    /// Historical warning presentation policy, migrated without changing selected scope or timing.
    warnings: OldWarningPresentation,
    /// Explicit fuel assumption, retained without inventing measured composition.
    fuel: Fuel,
    /// Retained popup foreground/background colors; current contrast rules still apply.
    warning_colors: WarningColors,
    /// Retained control map; current screen/recovery/reachability rules are revalidated.
    controls: LegacyControlMap,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Frozen widget record; current defaults are added without changing historical field order.
struct LegacyWidgetV3 {
    /// Historical nonzero identity candidate; uniqueness is checked after migration.
    id: u16,
    /// Referenced view ID, preserved without substituting an array index.
    view: u8,
    /// Canonical measurement channel retained by migration.
    channel: Channel,
    /// Logical historical grid position and span; no automatic repacking during migration.
    placement: Placement,
    /// Historical bounded widget label; retained verbatim for current validation.
    label: heapless::String<24>,
    /// Historical numeric/history options, mapped without losing requested visibility.
    display: OldDisplayOptions,
    /// Historical warning rule; new window/latch/snooze fields receive explicit defaults.
    warning: OldWarningSettings,
    /// Historical gauge shape/range; canonical endpoints are preserved.
    gauge: OldGauge,
    /// Historical per-role palette, including dormant roles.
    colors: WidgetColors,
}
impl LegacyConfigV3 {
    /// Return the original widget count before consuming the fixture for migration.
    #[cfg(test)]
    pub(super) fn widget_count(&self) -> usize { self.widgets.len() }

    /// Consume the historical candidate and return a fully validated current configuration.
    /// Add 120-second history, landscape with inherited views, default LED and
    /// advanced settings, and disabled BLE.
    ///
    /// # Errors
    ///
    /// Reject a mismatched version, capacity failure or invalid retained settings.
    ///
    /// Default and maximum schema-three files keep their widget counts in
    /// [`frozen_v3_default_and_maximum_are_canonical`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/legacy_v3/tests.rs).
    pub(super) fn upgrade(self) -> Result<ValidatedConfig, ConfigError> {
        if self.version != 3 {
            return Err(ConfigError::Version);
        }
        let mut widgets = heapless::Vec::new();
        for widget in self.widgets {
            let display: crate::DisplayOptions = widget.display.into();
            widgets
                .push(Widget {
                    id: widget.id,
                    view: widget.view,
                    channel: widget.channel.into(),
                    placement: widget.placement,
                    label: widget.label,
                    advanced: AdvancedDisplay::for_channel(widget.channel, display.afr.enabled()),
                    display,
                    warning: widget.warning.into(),
                    gauge: widget.gauge.into(),
                    colors: widget.colors,
                })
                .map_err(|_widget| ConfigError::Payload)?;
        }
        validate(Config {
            version: VERSION,
            catalogue_version: self.catalogue_version,
            boot_view: self.boot_view,
            views: upgrade_views(self.views),
            widgets,
            sources: self.sources,
            warnings: self.warnings.into(),
            fuel: self.fuel,
            warning_colors: self.warning_colors,
            controls: self.controls.into(),
            history_seconds: [120; 8],
            reduced_motion: false,
            led: LedSettings::default(),
            orientation: Orientation::Landscape,
            ble: BleSettings::DEFAULT,
        })
        .map_err(ConfigError::Validation)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// Frozen variant indices; acknowledgment actions did not exist in version three.
enum LegacyControlAction {
    /// No action.
    None,
    /// Advance the screen cycle.
    NextScreen,
    /// Reverse the screen cycle.
    PreviousScreen,
    /// Select Dashboard.
    Dashboard,
    /// Select Debug.
    Debug,
    /// Select Logs.
    Logs,
    /// Advance the configured view cycle.
    NextView,
    /// Reverse the configured view cycle.
    PreviousView,
    /// Toggle the shared boost-unit preference.
    ToggleBoostUnits,
    /// Cycle the FPS overlay mode.
    CycleFps,
    /// Request accumulated-statistics reset.
    ResetStatistics,
    /// Cycle the configured backlight levels.
    CycleBrightness,
    /// Toggle the backlight state.
    ToggleBacklight,
    /// Increase backlight brightness.
    BrightnessUp,
    /// Decrease backlight brightness.
    BrightnessDown,
    /// Scroll toward older log entries.
    ScrollOlder,
    /// Scroll toward newer log entries.
    ScrollNewer,
    /// Resume following the newest log entries.
    LogsLive,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Frozen tap/hold pair, converted by variant without substituting default actions.
struct LegacyButtonBinding {
    /// Historical short-press action.
    tap: LegacyControlAction,
    /// Historical hold action; current reserved-Y validation still applies.
    hold: LegacyControlAction,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Frozen bindings for one screen; physical button ordering is unchanged.
struct LegacyScreenBindings {
    /// A/B/X/Y physical button order, preserved during conversion.
    buttons: [LegacyButtonBinding; 4],
    /// Historical rotation action, retained with later compatibility validation.
    encoder_rotation: RotationAction,
    /// Historical encoder click action, converted by exact variant.
    encoder_click: LegacyControlAction,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Frozen control policy; migration preserves timing and delegates reachability admission.
struct LegacyControlMap {
    /// Historical remappable hold threshold in milliseconds; reserved recovery remains independent.
    hold_ms: u16,
    /// Dashboard/Debug/Logs binding order, preserved during conversion.
    screens: [LegacyScreenBindings; 3],
}
impl From<LegacyControlAction> for ControlAction {
    /// Map `value` one-to-one to the current action; returns no newly introduced acknowledgment.
    ///
    /// Default and maximum schema-three files keep their widget counts in
    /// [`frozen_v3_default_and_maximum_are_canonical`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/legacy_v3/tests.rs).
    #[inline]
    fn from(value: LegacyControlAction) -> Self {
        match value {
            LegacyControlAction::None => Self::None,
            LegacyControlAction::NextScreen => Self::NextScreen,
            LegacyControlAction::PreviousScreen => Self::PreviousScreen,
            LegacyControlAction::Dashboard => Self::Dashboard,
            LegacyControlAction::Debug => Self::Debug,
            LegacyControlAction::Logs => Self::Logs,
            LegacyControlAction::NextView => Self::NextView,
            LegacyControlAction::PreviousView => Self::PreviousView,
            LegacyControlAction::ToggleBoostUnits => Self::ToggleBoostUnits,
            LegacyControlAction::CycleFps => Self::CycleFps,
            LegacyControlAction::ResetStatistics => Self::ResetStatistics,
            LegacyControlAction::CycleBrightness => Self::CycleBrightness,
            LegacyControlAction::ToggleBacklight => Self::ToggleBacklight,
            LegacyControlAction::BrightnessUp => Self::BrightnessUp,
            LegacyControlAction::BrightnessDown => Self::BrightnessDown,
            LegacyControlAction::ScrollOlder => Self::ScrollOlder,
            LegacyControlAction::ScrollNewer => Self::ScrollNewer,
            LegacyControlAction::LogsLive => Self::LogsLive,
        }
    }
}
impl From<LegacyControlMap> for ControlMap {
    /// Convert `value` preserving threshold, screen order and every binding; returns an unvalidated map.
    ///
    /// Default and maximum schema-three files keep their widget counts in
    /// [`frozen_v3_default_and_maximum_are_canonical`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/legacy_v3/tests.rs).
    #[inline]
    fn from(value: LegacyControlMap) -> Self {
        Self {
            hold_ms: value.hold_ms,
            screens: value.screens.map(|screen| {
                ScreenBindings {
                    buttons: screen.buttons.map(|binding| {
                        ButtonBinding {
                            tap: binding.tap.into(),
                            hold: binding.hold.into(),
                        }
                    }),
                    encoder_rotation: screen.encoder_rotation,
                    encoder_click: screen.encoder_click.into(),
                }
            }),
        }
    }
}
