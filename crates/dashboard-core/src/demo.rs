//! Synthetic bench values, evaluated from acquisition time rather than frames.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::demo;
//! let mut model = AcquisitionOwner::demo();
//! assert!(
//!     model.ingest_batch(demo::values(42), 42),
//!     "synthetic batch accepted"
//! );
//! assert!(
//!     model.ingest_ignition_demo(demo::ignition_values(42), 42),
//!     "matching corrections"
//! );
//! ```
use num_traits::ToPrimitive as _;

use crate::cylinders::Cylinder;

/// Returns synthetic values at `elapsed_ms` milliseconds since the demo origin,
/// in sensor order: boost bar, oil/coolant/DSG/IAT/EGT degrees Celsius, battery
/// volts, lambda ratio.
///
/// Nominal ranges are respectively `0.3..=2`, `5..=115`,
/// `81..=95`, `35..=115`, `-10..=70`, `200..=1200`, `9.5..=14.5`, `0.75..=1.25`.
/// Integer phase reduction preserves short-step motion at long uptimes; this
/// stateless approximate sine model supplies no vehicle qualification.
///
/// # Examples
///
/// ```
/// use dashboard_core::demo::values;
/// let [boost, _, coolant, _, _, _, _, lambda] = values(u64::MAX);
/// assert!((0.3..=2.0).contains(&boost), "bounded boost");
/// assert!((81.0..=95.0).contains(&coolant), "coolant in Celsius");
/// assert!((0.75..=1.25).contains(&lambda), "lambda ratio");
/// ```
#[inline]
#[must_use = "consume the synthetic canonical channels"]
pub fn values(elapsed_ms: u64) -> [f32; 8] {
    // Reduce integer micro-radian phases before converting to f32. Uptime
    // therefore never consumes the precision needed for a 10 ms step.
    // Tau is rounded to one micro-radian for synthetic values only (~0.049 ppm).
    /// Rounded full-turn phase in microradians; also the synthetic time-reduction period in ms.
    const TAU_MICRORADIANS: u64 = 6_283_185;
    let reduced_ms = elapsed_ms.strict_rem(TAU_MICRORADIANS);
    let wave = |rate_milliradians_per_second: u64| {
        // Largest rate is 500: multiplication stays below 3.2 billion.
        let phase = reduced_ms
            .strict_mul(rate_milliradians_per_second)
            .strict_rem(TAU_MICRORADIANS);
        // Fewer than 2^23 microradians remain, exactly representable in binary32.
        phase
            .to_f32()
            .map_or(f32::NAN, |angle| micromath::F32(angle / 1_000_000.0).sin().0)
    };
    [
        (0.3 + 2.2 * wave(500).abs()).min(2.0),
        60.0 + 55.0 * wave(300),
        88.0 + 7.0 * wave(400),
        75.0 + 40.0 * wave(350),
        30.0 + 40.0 * wave(250),
        200.0 + 1000.0 * wave(40).abs(),
        12.0 + 2.5 * wave(150),
        1.0 + 0.25 * wave(450),
    ]
}

/// Returns four synthetic signed corrections in degrees at acquisition
/// `elapsed_ms` milliseconds, in cylinder-number order.
///
/// Independent phases range
/// from -6 to +1 degrees, including zero plateaus, to exercise OK/RET rendering.
/// Integer phase reduction handles the full u64 uptime range without overflow;
/// this generator supplies no ECU measurement, decoder or vehicle qualification.
///
/// # Examples
///
/// ```
/// use dashboard_core::demo::ignition_values;
/// let [first, _, _, _] = ignition_values(4000);
/// assert_eq!(
///     first.to_bits(),
///     (-6.0_f32).to_bits(),
///     "maximum synthetic retard"
/// );
/// assert_eq!(
///     ignition_values(8000).map(f32::to_bits),
///     ignition_values(0).map(f32::to_bits),
///     "phase wraps"
/// );
/// ```
#[inline]
#[must_use = "use the four synthetic correction values"]
pub fn ignition_values(elapsed_ms: u64) -> [f32; 4] {
    let Ok(phase) = u16::try_from(elapsed_ms.strict_rem(8_000)) else {
        return [f32::NAN; 4];
    };
    Cylinder::ALL.map(|cylinder| {
        let offset = match cylinder {
            Cylinder::One => 0,
            Cylinder::Two => 1700,
            Cylinder::Three => 3400,
            Cylinder::Four => 5100,
        };
        let local = phase.strict_add(offset).strict_rem(8_000);
        match local {
            0..2_000 => 0.0,
            2_000..4_000 => -6.0 * f32::from(local.strict_sub(2_000)) / 2_000.0,
            4_000..6_000 => -6.0 + 6.0 * f32::from(local.strict_sub(4_000)) / 2_000.0,
            _ => f32::from(local.strict_sub(6_000)) / 2_000.0,
        }
    })
}

#[cfg(test)]
/// Check wrap and waveform boundaries without comparing approximate sines for equality.
mod tests {
    use super::{ignition_values, values};
    use crate::cylinders::Cylinder;
    use crate::samples::SensorId;
    /// Reduction at the longest uptime retains each canonical lane. The
    /// first cylinder starts retard with a negative signed zero.
    ///
    /// # Panics
    /// Panics for a phase discontinuity or a changed boundary sign.
    #[test]
    fn maximum_uptime_preserves_phases_and_signed_zero() {
        let actual = values(u64::MAX);
        let reduced = values(u64::MAX.strict_rem(6_283_185));
        for id in SensorId::ALL {
            assert_eq!(id.lane(&actual).to_bits(), id.lane(&reduced).to_bits(), "sample {id:?}");
        }
        let [one, _, _, _] = ignition_values(2000);
        assert_eq!(one.to_bits(), (-0.0_f32).to_bits(), "retard ramp starts at signed zero");
        let last = ignition_values(u64::MAX);
        let wrapped = ignition_values(u64::MAX.strict_rem(8000));
        for ((cylinder, current), expected) in Cylinder::ALL.into_iter().zip(last).zip(wrapped) {
            assert_eq!(current.to_bits(), expected.to_bits(), "cylinder {cylinder:?}");
        }
    }
}
