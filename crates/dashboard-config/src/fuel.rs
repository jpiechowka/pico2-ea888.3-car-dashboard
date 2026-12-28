//! Stoichiometric assumption validation and bounded mass-fraction arithmetic.
//!
//! Volume composition is converted using the supplied component densities; this
//! calculation neither measures fuel nor compensates densities for temperature.
use core::ops::ControlFlow;

use super::in_range;
use crate::{CompositionOrigin, DensityReference, ErrorCode, Field, Fuel, ValidationError};

/// Validate `fuel`, reporting each independent error through `emit` until it breaks.
///
/// Returns `Break(())` on visitor cancellation, `Continue(None)` for any invalid input,
/// or `Continue(Some(ratio))` for a finite 5..=25 air/fuel mass ratio. No identity is issued.
/// Blend arithmetic runs only after finite input/range/order/reference checks; admitted
/// positive density bounds prevent a zero denominator, including pure-component endpoints.
///
/// The two blend bases and their pure-component endpoints are exercised in
/// [`fuel_rejects_invalid_inputs_and_decreases_monotonically_by_either_basis`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
pub(super) fn visit_stoichiometry(
    fuel: Fuel,
    mut emit: impl FnMut(ValidationError) -> ControlFlow<()>,
) -> ControlFlow<(), Option<f32>> {
    let mut valid = true;
    /// Mark invalid finite/range inputs, emit field context and propagate visitor cancellation.
    macro_rules! bounded {
        ($value:expr, $low:expr, $high:expr, $field:expr) => {
            if !in_range($value, $low, $high) {
                valid = false;
                emit(ValidationError::new(ErrorCode::Bounds, $field))?;
            }
        };
    }
    let ratio = match fuel {
        Fuel::EquivalentGasoline => 14.7,
        Fuel::Stoichiometric { ratio } => ratio,
        Fuel::MassBlend { inputs: blend, origin } | Fuel::VolumeBlend { inputs: blend, origin } => {
            bounded!(blend.percent, 0.0, 100.0, Field::FuelPercent);
            bounded!(blend.gasoline_stoich, 5.0, 25.0, Field::FuelGasolineRatio);
            bounded!(blend.ethanol_stoich, 5.0, 25.0, Field::FuelEthanolRatio);
            bounded!(blend.gasoline_density, 0.5, 1.2, Field::FuelGasolineDensity);
            bounded!(blend.ethanol_density, 0.5, 1.2, Field::FuelEthanolDensity);
            if in_range(blend.gasoline_stoich, 5.0, 25.0)
                && in_range(blend.ethanol_stoich, 5.0, 25.0)
                && blend.gasoline_stoich <= blend.ethanol_stoich
            {
                valid = false;
                emit(ValidationError::new(ErrorCode::FuelBasis, Field::FuelGasolineRatio))?;
            }
            match blend.density_reference {
                DensityReference::CommonCelsius(value) => bounded!(value, -30.0, 60.0, Field::FuelReference),
                DensityReference::UnknownAssumed
                    if matches!(fuel, Fuel::VolumeBlend { inputs: _, origin: _ })
                        && origin == CompositionOrigin::Measured =>
                {
                    valid = false;
                    emit(ValidationError::new(ErrorCode::FuelBasis, Field::FuelReference))?;
                }
                DensityReference::UnknownAssumed => {}
            }
            if !valid {
                return ControlFlow::Continue(None);
            }
            let fraction = blend.percent / 100.0;
            let mass_fraction = if matches!(fuel, Fuel::VolumeBlend { inputs: _, origin: _ }) {
                let ethanol = fraction * blend.ethanol_density;
                ethanol / ((1.0 - fraction) * blend.gasoline_density + ethanol)
            } else {
                fraction
            };
            (1.0 - mass_fraction) * blend.gasoline_stoich + mass_fraction * blend.ethanol_stoich
        }
    };
    bounded!(ratio, 5.0, 25.0, Field::FuelRatio);
    ControlFlow::Continue(valid.then_some(ratio))
}
