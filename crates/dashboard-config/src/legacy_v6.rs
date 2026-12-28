//! Frozen host-only v6 container; widget/readout vocabulary is frozen separately.
use heapless::Vec;
use serde::{Deserialize, Serialize};

use super::legacy_widget_v6::{LegacyWidget, upgrade_widgets};
use crate::{
    BleSettings,
    ChannelSource,
    Config,
    ConfigError,
    ControlMap,
    Fuel,
    LedSettings,
    MAX_VIEWS,
    MAX_WIDGETS,
    Orientation,
    VERSION,
    ValidatedConfig,
    View,
    WarningColors,
    WarningPresentation,
    validate,
};
/// Frozen version-six field order; migration updates the schema and adds Global ignition popup layout.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LegacyConfigV6 {
    /// Historical schema number; upgrade rejects a value different from this frozen container version.
    version: u16,
    /// Documentary catalogue revision, retained for current semantic admission.
    catalogue_version: u16,
    /// Initial view ID, retained without reindexing.
    boot_view: u8,
    /// Bounded historical view list; order and IDs survive migration.
    views: Vec<View, MAX_VIEWS>,
    /// Bounded historical widget list; migration never drops an instance to gain capacity.
    widgets: Vec<LegacyWidget, MAX_WIDGETS>,
    /// Eight channel-indexed documentary source selections, retained for current validation.
    sources: [ChannelSource; 8],
    /// Historical warning presentation policy, migrated without changing selected scope or timing.
    warnings: WarningPresentation,
    /// Explicit fuel assumption, retained without inventing measured composition.
    fuel: Fuel,
    /// Retained popup foreground/background colors; current contrast rules still apply.
    warning_colors: WarningColors,
    /// Retained control map; current screen/recovery/reachability rules are revalidated.
    controls: ControlMap,
    /// Per-channel history seconds, retained in stable channel order.
    history_seconds: [u16; 8],
    /// Retained animation-reduction policy.
    reduced_motion: bool,
    /// Retained dashboard RGB policy; unrelated to standalone probe status.
    led: LedSettings,
    /// Retained default panel mounting direction.
    orientation: Orientation,
    /// Retained bounded BLE settings; migration never enables traffic.
    ble: BleSettings,
}

impl LegacyConfigV6 {
    /// Consume a version-six candidate and return current semantic admission.
    /// Preserve orientation and all retained settings.
    ///
    /// # Errors
    ///
    /// Reject a mismatched version, widget or band capacity failure, or invalid
    /// retained settings. No partial configuration is published.
    ///
    /// The last scalar-only schema retains its contents and has canonical output in
    /// [`frozen_schema_six_preserves_every_field_and_canonical_output`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/legacy_v6.rs).
    pub(super) fn upgrade(self) -> Result<ValidatedConfig, ConfigError> {
        if self.version != 6 {
            return Err(ConfigError::Version);
        }
        validate(Config {
            version: VERSION,
            catalogue_version: self.catalogue_version,
            boot_view: self.boot_view,
            views: self.views,
            widgets: upgrade_widgets(self.widgets)?,
            sources: self.sources,
            warnings: self.warnings,
            fuel: self.fuel,
            warning_colors: self.warning_colors,
            controls: self.controls,
            history_seconds: self.history_seconds,
            reduced_motion: self.reduced_motion,
            led: self.led,
            orientation: self.orientation,
            ble: self.ble,
        })
        .map_err(ConfigError::Validation)
    }
}
