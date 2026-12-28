//! Frozen schema-four through schema-six widget wire boundary; new selector/readout tags reject.
use heapless::String;
use serde::{Deserialize, Serialize};

use crate::{
    AdvancedDisplay,
    Band,
    Channel,
    ConfigError,
    DisplayOptions,
    Gauge,
    MAX_WIDGETS,
    PeakSelection,
    Placement,
    Readout,
    ReferenceMode,
    Secondary,
    WarningSettings,
    Widget,
    WidgetColors,
};

/// One channel presentation and warning rule, placed within its referenced view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LegacyWidget {
    /// Unique nonzero identifier across every view.
    id: u16,
    /// Existing view ID; not an array index.
    view: u8,
    /// Shared measurement channel; multiple widgets may present the same sample.
    channel: Channel,
    /// Logical cell position and span; 2×1 remains horizontal in portrait.
    placement: Placement,
    /// Printable nonblank label; admission allows twelve bytes per spanned column.
    label: String<24>,
    /// Numeric precision and optional graph/statistic visibility.
    display: DisplayOptions,
    /// Raw-sample warning rule, independent of presentation smoothing.
    warning: WarningSettings,
    /// Gauge shape and canonical range; not an engine operating-limit recommendation.
    gauge: Gauge,
    /// Per-role RGB565 colors with required pairwise contrast.
    colors: WidgetColors,
    /// Readout units, timing, peak/reference and bounded gauge-band presentation.
    advanced: LegacyAdvancedDisplay,
}

/// Display units only; validation rejects combinations incompatible with the measurement channel.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum LegacyReadout {
    /// Temperature in degrees Celsius.
    Celsius,
    /// Temperature converted to degrees Fahrenheit.
    Fahrenheit,
    /// Pressure follows the runtime bar/PSI toggle.
    FollowBoost,
    /// Fixed bar display, unaffected by the toggle.
    Bar,
    /// Fixed PSI display, unaffected by the toggle.
    Psi,
    /// Fixed kilopascal display.
    Kpa,
    /// ECU supply voltage in volts.
    Volts,
    /// Dimensionless lambda without a fuel conversion.
    Lambda,
    /// Fuel-assumption-derived equivalent AFR.
    Afr,
    /// Lambda primary readout with equivalent AFR decoration.
    LambdaAndAfr,
}

/// Historical eight-field display wire order, independent of current readout variants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyAdvancedDisplay {
    /// At most three retained bands, with finite canonical endpoints validated after migration.
    bands: heapless::Vec<Band, 3>,
    /// Finite canonical reference; manual mode additionally requires its scalar domain.
    reference: f32,
    /// Smoothing milliseconds: zero or 50..=5000 after admission.
    smoothing_ms: u16,
    /// Peak-hold milliseconds, 100..=60000 after admission.
    peak_hold_ms: u16,
    /// Closed historical scalar readout vocabulary; channel compatibility is validated after migration.
    readout: LegacyReadout,
    /// Retained pressure companion selection; non-boost widgets require None.
    secondary: Secondary,
    /// Retained raw-extremum marker selection.
    peak_mode: PeakSelection,
    /// Retained reference-marker selection; manual values never establish an ECU target.
    reference_mode: ReferenceMode,
}

impl LegacyWidget {
    /// Return the current widget by consuming the frozen widget, preserving every
    /// scalar field and mapping closed readout variants.
    ///
    /// # Errors
    ///
    /// Propagate a band capacity mismatch if the current model ever cannot
    /// retain all three historical bands.
    ///
    /// The last scalar-only schema retains its contents and has canonical output in
    /// [`frozen_schema_six_preserves_every_field_and_canonical_output`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/legacy_v6.rs).
    pub(super) fn upgrade(self) -> Result<Widget, ConfigError> {
        let old = self.advanced;
        let mut advanced = AdvancedDisplay::for_channel(self.channel, self.display.afr.enabled());
        advanced.reference = old.reference;
        advanced.smoothing_ms = old.smoothing_ms;
        advanced.peak_hold_ms = old.peak_hold_ms;
        advanced.readout = match old.readout {
            LegacyReadout::Celsius => Readout::Celsius,
            LegacyReadout::Fahrenheit => Readout::Fahrenheit,
            LegacyReadout::FollowBoost => Readout::FollowBoost,
            LegacyReadout::Bar => Readout::Bar,
            LegacyReadout::Psi => Readout::Psi,
            LegacyReadout::Kpa => Readout::Kpa,
            LegacyReadout::Volts => Readout::Volts,
            LegacyReadout::Lambda => Readout::Lambda,
            LegacyReadout::Afr => Readout::Afr,
            LegacyReadout::LambdaAndAfr => Readout::LambdaAndAfr,
        };
        advanced.secondary = old.secondary;
        advanced.peak_mode = old.peak_mode;
        advanced.reference_mode = old.reference_mode;
        advanced.set_bands(&old.bands).map_err(ConfigError::Validation)?;
        Ok(Widget {
            id: self.id,
            view: self.view,
            channel: self.channel.into(),
            placement: self.placement,
            label: self.label,
            display: self.display,
            warning: self.warning,
            gauge: self.gauge,
            colors: self.colors,
            advanced,
        })
    }
}

/// Return upgraded `widgets` without dropping or reordering entries; input and
/// output capacities are identical.
///
/// # Errors
///
/// A failed band conversion or insufficient slot capacity rejects the
/// complete list. No partial collection escapes.
///
/// The last scalar-only schema retains its contents and has canonical output in
/// [`frozen_schema_six_preserves_every_field_and_canonical_output`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/legacy_v6.rs).
pub(super) fn upgrade_widgets(
    widgets: heapless::Vec<LegacyWidget, MAX_WIDGETS>
) -> Result<heapless::Vec<Widget, MAX_WIDGETS>, ConfigError> {
    let mut upgraded = heapless::Vec::new();
    for widget in widgets {
        upgraded
            .push(widget.upgrade()?)
            .map_err(|_widget| ConfigError::Payload)?;
    }
    Ok(upgraded)
}
