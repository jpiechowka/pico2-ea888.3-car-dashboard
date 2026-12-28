//! Build complete legacy text lanes for both rendering and retained-state comparison.
use core::ops::{Deref, DerefMut};

use heapless::String;

use crate::presentation::number;
use crate::thresholds::BAR_TO_PSI;

/// Six text lanes of up to 16 UTF-8 bytes each.
///
/// Scalar lanes hold visible text.
/// Ignition uses the first four lanes for cylinders and the remaining two for
/// quality and source metadata. Unused lanes are empty.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, temperature};
/// let lanes = temperature(90.0, 94.0, None);
/// let CellText([current, mean, max, ..]) = lanes;
/// assert_eq!(current.as_str(), "90C", "current Celsius");
/// assert!(mean.is_empty(), "absent average");
/// assert_eq!(max.as_str(), "MAX 94C", "maximum Celsius");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct CellText(
    /// Owned display and cache lanes in renderer order.
    pub [String<16>; 6],
);

impl Deref for CellText {
    /// Borrow the six lanes without copying formatted text.
    type Target = [String<16>; 6];

    /// Return all lanes in display and metadata order.
    #[inline]
    fn deref(&self) -> &Self::Target { &self.0 }
}

impl DerefMut for CellText {
    /// Return an exclusive borrow of all six lanes for formatting and drawing.
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 }
}

/// Copy a complete bounded `value` into one text lane. Oversized labels return
/// `--`, or a blank lane if even that marker exceeds the destination capacity.
///
/// A transport fault replaces only the affected cylinder label. See
/// [`bounded_precision_and_independent_faults`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/ignition_render.rs).
pub(crate) fn label<const CAPACITY: usize>(value: &str) -> String<CAPACITY> {
    String::try_from(value).unwrap_or_else(|_capacity| String::try_from("--").unwrap_or_default())
}

/// Returns legacy current/alternate-unit/maximum text for `value` and `maximum`
/// in relative bar.
///
/// `psi` chooses PSI primary with one decimal, otherwise bar
/// with two. Inputs are not qualified here; invalid or oversized numbers become unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, boost};
/// let CellText([current, alternate, peak, ..]) = boost(1.0, 1.5, false);
/// assert_eq!(current.as_str(), "1.00", "selected bar value");
/// assert_eq!(alternate.as_str(), "14.5 PSI", "alternate pressure in PSI");
/// assert_eq!(peak.as_str(), "MAX 1.50", "peak in bar");
/// let CellText([overflow, ..]) = boost(f32::MAX, 1.5, true);
/// assert_eq!(overflow.as_str(), "--", "oversized pressure");
/// ```
#[must_use = "use both pressure units and peak text for the same sample"]
#[inline]
pub fn boost(
    value: f32,
    maximum: f32,
    psi: bool,
) -> CellText {
    let CellText(mut text) = CellText::default();
    if psi {
        number(&mut text[0], "", value * BAR_TO_PSI, 1, "");
        number(&mut text[1], "", value, 2, " BAR");
        number(&mut text[2], "MAX ", maximum * BAR_TO_PSI, 1, "");
    } else {
        number(&mut text[0], "", value, 2, "");
        number(&mut text[1], "", value * BAR_TO_PSI, 1, " PSI");
        number(&mut text[2], "MAX ", maximum, 2, "");
    }
    CellText(text)
}
/// Returns lambda-ratio `value` to three decimals, gasoline-equivalent AFR and
/// explicit 14.7 reference text.
///
/// AFR outside `0.01..=999.99` (including nonfinite)
/// becomes `--`; a nonfinite ratio is also unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, lambda};
/// let CellText([ratio, afr, reference, ..]) = lambda(1.0);
/// assert_eq!(ratio.as_str(), "1.000", "unitless lambda");
/// assert_eq!(afr.as_str(), "AFR 14.70", "gasoline equivalent");
/// assert_eq!(reference.as_str(), "EQ 14.7", "explicit reference");
/// let CellText([invalid, unavailable, ..]) = lambda(f32::NAN);
/// assert_eq!(invalid.as_str(), "--", "invalid ratio");
/// assert_eq!(unavailable.as_str(), "AFR --", "unavailable AFR");
/// ```
#[must_use = "retain the equivalent fuel assumption with the ratio"]
#[inline]
pub fn lambda(value: f32) -> CellText {
    // A display convention, not the measured stoichiometry of the fuel in the
    // tank. E5 is an upper ethanol-content label, not an exact composition.
    /// Assumed gasoline stoichiometric mass ratio, never a measured fuel/ECU target.
    const GASOLINE_EQUIVALENT_SCALE: f32 = 14.7;
    let CellText(mut text) = CellText::default();
    number(&mut text[0], "", value, 3, "");
    let afr = value * GASOLINE_EQUIVALENT_SCALE;
    if (0.01..=999.99).contains(&afr) {
        number(&mut text[1], "AFR ", afr, 2, "");
    } else {
        text[1] = label("AFR --");
    }
    number(&mut text[2], "EQ ", GASOLINE_EQUIVALENT_SCALE, 1, "");
    CellText(text)
}
/// Returns current `value`, `minimum` and `maximum` volts to one decimal with V
/// suffixes. Caller supplies qualified values; formatting failure marks a whole lane unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, battery};
/// let CellText([now, low, high, ..]) = battery(12.5, f32::MIN, 14.5);
/// assert_eq!(now.as_str(), "12.5V", "current voltage");
/// assert_eq!(low.as_str(), "--", "overflowing minimum");
/// assert_eq!(high.as_str(), "MAX 14.5V", "maximum stays visible");
/// ```
#[must_use = "use the formatted voltage and extrema for display"]
#[inline]
pub fn battery(
    value: f32,
    minimum: f32,
    maximum: f32,
) -> CellText {
    let CellText(mut text) = CellText::default();
    number(&mut text[0], "", value, 1, "V");
    number(&mut text[1], "MIN ", minimum, 1, "V");
    number(&mut text[2], "MAX ", maximum, 1, "V");
    CellText(text)
}
/// Returns current `value`, optional `average` and `maximum` degrees Celsius
/// rounded to whole degrees.
///
/// `None` leaves the average lane empty. No qualification
/// occurs here, and oversized formatting marks the whole lane unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, temperature};
/// let CellText([current, mean, max, ..]) = temperature(-5.0, f32::INFINITY, Some(-2.0));
/// assert_eq!(current.as_str(), "-5C", "subzero temperature");
/// assert_eq!(mean.as_str(), "AVG -2C", "subzero average");
/// assert_eq!(max.as_str(), "--", "nonfinite maximum");
/// ```
#[must_use = "use the formatted temperatures for display"]
#[inline]
pub fn temperature(
    value: f32,
    maximum: f32,
    average: Option<f32>,
) -> CellText {
    let CellText(mut text) = CellText::default();
    number(&mut text[0], "", value, 0, "C");
    if let Some(mean) = average {
        number(&mut text[1], "AVG ", mean, 0, "C");
    }
    number(&mut text[2], "MAX ", maximum, 0, "C");
    CellText(text)
}

/// Regression coverage for legacy text shared by the cache and painter.
#[cfg(test)]
mod tests {
    use super::{CellText, battery, boost, lambda, temperature};

    /// A failed conversion or oversized suffix must never leave a plausible partial reading.
    ///
    /// # Panics
    /// Panics if a failed lane renders a value or changes a neighboring label.
    #[test]
    fn unavailable_lanes_keep_their_valid_neighbors() {
        let CellText([now, low, high, ..]) = battery(0.0, f32::MIN, 14.5);
        assert_eq!(now.as_str(), "0.0V");
        assert_eq!(low.as_str(), "--");
        assert_eq!(high.as_str(), "MAX 14.5V");

        let CellText([primary, alternate, peak, ..]) = boost(f32::MAX, 1.0, true);
        assert_eq!(primary.as_str(), "--");
        assert_eq!(alternate.as_str(), "--");
        assert_eq!(peak.as_str(), "MAX 14.5");

        let CellText([ratio, afr, reference, ..]) = lambda(f32::NAN);
        assert_eq!(ratio.as_str(), "--");
        assert_eq!(afr.as_str(), "AFR --");
        assert_eq!(reference.as_str(), "EQ 14.7");

        let CellText([current, mean, max, ..]) = temperature(-5.0, f32::INFINITY, None);
        assert_eq!(current.as_str(), "-5C");
        assert!(mean.is_empty());
        assert_eq!(max.as_str(), "--");
    }
}
