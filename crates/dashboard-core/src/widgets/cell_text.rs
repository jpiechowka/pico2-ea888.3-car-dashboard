//! Build complete legacy text lanes for both rendering and retained-state comparison.
use heapless::String;

use crate::presentation::number;
use crate::thresholds::BAR_TO_PSI;

/// Six text lanes of up to 16 UTF-8 bytes each. Scalar lanes hold visible text.
/// Ignition uses the first four lanes for cylinders and the remaining two for
/// quality and source metadata. Unused lanes are empty.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::{CellText, temperature};
///
/// let lanes: CellText = temperature(90.0, 94.0, None);
/// let [current, mean, max, ..] = lanes;
/// assert_eq!(current.as_str(), "90C");
/// assert!(mean.is_empty());
/// assert_eq!(max.as_str(), "MAX 94C");
/// ```
pub type CellText = [String<16>; 6];
/// Copy a complete bounded `value` into one text lane. Oversized labels return
/// `--`, or a blank lane if even that marker exceeds the destination capacity.
pub(crate) fn label<const CAPACITY: usize>(value: &str) -> String<CAPACITY> {
    String::try_from(value).unwrap_or_else(|_capacity| String::try_from("--").unwrap_or_default())
}

/// Returns six empty owned text lanes without allocation.
fn empty() -> CellText { core::array::from_fn(|_| String::new()) }

/// Returns legacy current/alternate-unit/maximum text for `value` and `maximum`
/// in relative bar; `psi` chooses PSI primary with one decimal, otherwise bar
/// with two. Inputs are not qualified here; invalid or oversized numbers become unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::boost;
///
/// let [current, alternate, peak, ..] = boost(1.0, 1.5, false);
/// assert_eq!(current.as_str(), "1.00");
/// assert_eq!(alternate.as_str(), "14.5 PSI");
/// assert_eq!(peak.as_str(), "MAX 1.50");
/// let [overflow, ..] = boost(f32::MAX, 1.5, true);
/// assert_eq!(overflow.as_str(), "--");
/// ```
pub fn boost(
    value: f32,
    maximum: f32,
    psi: bool,
) -> CellText {
    let mut text = empty();
    if psi {
        number(&mut text[0], "", value * BAR_TO_PSI, 1, "");
        number(&mut text[1], "", value, 2, " BAR");
        number(&mut text[2], "MAX ", maximum * BAR_TO_PSI, 1, "");
    } else {
        number(&mut text[0], "", value, 2, "");
        number(&mut text[1], "", value * BAR_TO_PSI, 1, " PSI");
        number(&mut text[2], "MAX ", maximum, 2, "");
    }
    text
}
/// Returns lambda-ratio `value` to three decimals, gasoline-equivalent AFR and
/// explicit 14.7 reference text. AFR outside `0.01..=999.99` (including nonfinite)
/// becomes `--`; a nonfinite ratio is also unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::lambda;
///
/// let [ratio, afr, reference, ..] = lambda(1.0);
/// assert_eq!(ratio.as_str(), "1.000");
/// assert_eq!(afr.as_str(), "AFR 14.70");
/// assert_eq!(reference.as_str(), "EQ 14.7");
/// let [invalid, unavailable, ..] = lambda(f32::NAN);
/// assert_eq!(invalid.as_str(), "--");
/// assert_eq!(unavailable.as_str(), "AFR --");
/// ```
pub fn lambda(value: f32) -> CellText {
    let mut text = empty();
    number(&mut text[0], "", value, 3, "");
    // A display convention, not the measured stoichiometry of the fuel in the
    // tank. E5 is an upper ethanol-content label, not an exact composition.
    /// Assumed gasoline stoichiometric mass ratio, never a measured fuel/ECU target.
    const GASOLINE_EQUIVALENT_SCALE: f32 = 14.7;
    let afr = value * GASOLINE_EQUIVALENT_SCALE;
    if (0.01..=999.99).contains(&afr) {
        number(&mut text[1], "AFR ", afr, 2, "");
    } else {
        text[1] = label("AFR --");
    }
    number(&mut text[2], "EQ ", GASOLINE_EQUIVALENT_SCALE, 1, "");
    text
}
/// Returns current `value`, `minimum` and `maximum` volts to one decimal with V
/// suffixes. Caller supplies qualified values; formatting failure marks a whole lane unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::battery;
///
/// let [now, low, high, ..] = battery(12.5, f32::MIN, 14.5);
/// assert_eq!(now.as_str(), "12.5V");
/// assert_eq!(low.as_str(), "--");
/// assert_eq!(high.as_str(), "MAX 14.5V");
/// ```
pub fn battery(
    value: f32,
    minimum: f32,
    maximum: f32,
) -> CellText {
    let mut text = empty();
    number(&mut text[0], "", value, 1, "V");
    number(&mut text[1], "MIN ", minimum, 1, "V");
    number(&mut text[2], "MAX ", maximum, 1, "V");
    text
}
/// Returns current `value`, optional `average` and `maximum` degrees Celsius
/// rounded to whole degrees; `None` leaves the average lane empty. No qualification
/// occurs here, and oversized formatting marks the whole lane unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::cell_text::temperature;
///
/// let [current, mean, max, ..] = temperature(-5.0, f32::INFINITY, Some(-2.0));
/// assert_eq!(current.as_str(), "-5C");
/// assert_eq!(mean.as_str(), "AVG -2C");
/// assert_eq!(max.as_str(), "--");
/// ```
pub fn temperature(
    value: f32,
    maximum: f32,
    average: Option<f32>,
) -> CellText {
    let mut text = empty();
    number(&mut text[0], "", value, 0, "C");
    if let Some(average) = average {
        number(&mut text[1], "AVG ", average, 0, "C");
    }
    number(&mut text[2], "MAX ", maximum, 0, "C");
    text
}

/// Regression coverage for legacy text shared by the cache and painter.
#[cfg(test)]
mod tests {
    use super::{battery, boost, lambda, temperature};

    /// A failed conversion or oversized suffix must never leave a plausible partial reading.
    #[test]
    fn unavailable_lanes_keep_their_valid_neighbors() {
        let [now, low, high, ..] = battery(0.0, f32::MIN, 14.5);
        assert_eq!(now.as_str(), "0.0V");
        assert_eq!(low.as_str(), "--");
        assert_eq!(high.as_str(), "MAX 14.5V");

        let [primary, alternate, peak, ..] = boost(f32::MAX, 1.0, true);
        assert_eq!(primary.as_str(), "--");
        assert_eq!(alternate.as_str(), "--");
        assert_eq!(peak.as_str(), "MAX 14.5");

        let [ratio, afr, reference, ..] = lambda(f32::NAN);
        assert_eq!(ratio.as_str(), "--");
        assert_eq!(afr.as_str(), "AFR --");
        assert_eq!(reference.as_str(), "EQ 14.7");

        let [current, mean, max, ..] = temperature(-5.0, f32::INFINITY, None);
        assert_eq!(current.as_str(), "-5C");
        assert!(mean.is_empty());
        assert_eq!(max.as_str(), "--");
    }
}
