//! Checked 12 MHz crystal PLL selection and Embassy-compatible SPI quantization.
//!
//! All calculations are integer/rational; displayed Hz truncate fractional SPI
//! rates. Public selections bound CPU/SPI requests before internal arithmetic.

use core::cmp::min;

use crate::{ClockSelection, ProfileId};

/// Admitted core-voltage setpoints; selection does not prove overclock stability.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ProfileId, Voltage, catalogue};
///
/// let stock = catalogue()
///     .iter()
///     .find(|entry| entry.id == ProfileId::Stock);
/// assert_eq!(
///     stock.map(|entry| entry.voltage),
///     Some(Voltage::V1_10),
///     "stock setpoint"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Voltage {
    /// 1100 mV setpoint.
    V1_10,
    /// 1150 mV setpoint.
    V1_15,
    /// 1200 mV setpoint.
    V1_20,
    /// 1250 mV setpoint.
    V1_25,
    /// 1300 mV setpoint.
    V1_30,
}

impl Voltage {
    /// Return the exact integer setpoint in mV; this is not an ADC measurement.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::Voltage;
    ///
    /// assert_eq!(
    ///     Voltage::V1_10.millivolts(),
    ///     1100,
    ///     "lowest selectable setpoint"
    /// );
    /// assert_eq!(
    ///     Voltage::V1_30.millivolts(),
    ///     1300,
    ///     "highest selectable setpoint"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the returned millivolts when displaying the configured setpoint"]
    pub const fn millivolts(self) -> u32 {
        match self {
            Self::V1_10 => 1100,
            Self::V1_15 => 1150,
            Self::V1_20 => 1200,
            Self::V1_25 => 1250,
            Self::V1_30 => 1300,
        }
    }
}

/// Unresolved Expert request; constructing/deserializing it does not validate clocks.
///
/// # Examples
///
/// A custom 290 MHz request must be exact, unlike the historical named preset.
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, CustomClock, Voltage, resolve};
///
/// let custom = CustomClock {
///     cpu_hz: 290_000_000,
///     spi_max_hz: 72_500_000,
///     voltage: Voltage::V1_30,
/// };
/// let result = resolve(ClockSelection::custom(custom));
/// assert_eq!(
///     result.map(|clock| clock.actual_cpu_hz),
///     Ok(290_000_000),
///     "exact custom PLL"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct CustomClock {
    /// Exact requested core Hz; [`resolve`] admits 12–300 MHz and requires a PLL solution.
    pub cpu_hz: u32,
    /// Maximum SPI Hz, 1–75 MHz and at most half the resolved peripheral clock.
    pub spi_max_hz: u32,
    /// Typed regulator setpoint, independent of frequency representability.
    pub voltage: Voltage,
}

/// PLL dividers: `12 MHz * fbdiv / refdiv / postdiv1 / postdiv2`.
///
/// Fields are public for transport. Only values produced by [`resolve`] carry
/// its validation; deserialization alone does not validate VCO or divider limits.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, Pll, ProfileId, resolve};
///
/// let expected = Pll {
///     refdiv: 1,
///     fbdiv: 125,
///     postdiv1: 5,
///     postdiv2: 2,
/// };
/// let stock = resolve(ClockSelection::named(ProfileId::Stock));
/// assert_eq!(
///     stock.map(|clock| clock.pll),
///     Ok(expected),
///     "12 MHz to 150 MHz"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Pll {
    /// Crystal reference divisor; this resolver searches 1 then 2.
    pub refdiv: u8,
    /// Feedback multiplier, 16–320, additionally restricted by the VCO range.
    pub fbdiv: u16,
    /// First post-divider, 1–7.
    pub postdiv1: u8,
    /// Second post-divider, 1–`postdiv1`.
    pub postdiv2: u8,
}

/// One SPI divider result with an integer request that reproduces it.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, ProfileId, SpiRate, resolve};
///
/// let stock = resolve(ClockSelection::named(ProfileId::Stock));
/// let expected = SpiRate {
///     request_hz: 37_500_000,
///     actual_hz: 37_500_000,
///     cpsdvsr: 2,
///     scr: 1,
/// };
/// let lower = stock.map(|clock| clock.spi_neighbors.below_or_equal);
/// assert_eq!(
///     lower,
///     Ok(Some(expected)),
///     "a 37.5 MHz request reproduces stock"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct SpiRate {
    /// An allowed integer request that reproduces these exact dividers.
    pub request_hz: u32,
    /// Truncated display value; compare rates using the divisors instead.
    pub actual_hz: u32,
    /// Even prescaler, 2–254; resolved public requests currently select 2.
    pub cpsdvsr: u8,
    /// Register value for the second divisor minus one, 0–255.
    pub scr: u8,
}

/// Nearest reproducible SPI rates on each side of a requested rational rate.
///
/// # Examples
///
/// The 300 MHz profile already requests the catalogue's 75 MHz SPI ceiling.
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, ProfileId, SpiNeighbors, resolve};
///
/// let top = resolve(ClockSelection::named(ProfileId::Cpu300Spi75));
/// let faster = top
///     .map(|clock| clock.spi_neighbors)
///     .map(|rates: SpiNeighbors| rates.above);
/// assert_eq!(faster, Ok(None), "no faster admitted rate");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct SpiNeighbors {
    /// Fastest rate no greater than the request, or `None` if no admitted witness exists.
    pub below_or_equal: Option<SpiRate>,
    /// Slowest rate strictly above the request, or `None` at the admitted ceiling.
    pub above: Option<SpiRate>,
}

/// Resolved register recipe and honest requested/actual metadata.
///
/// Successful [`resolve`] validates this value. Public fields and deserialization
/// do not preserve that guarantee for values assembled by another caller.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, ProfileId, ResolvedClock, resolve};
///
/// let timing = resolve(ClockSelection::named(ProfileId::Timing150Spi15));
/// let registers = timing.map(|clock: ResolvedClock| (clock.cpsdvsr, clock.scr));
/// assert_eq!(registers, Ok((2, 4)), "the timing reference divides by ten");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct ResolvedClock {
    /// Original core request, Hz; differs from actual only for the legacy profile.
    pub requested_cpu_hz: u32,
    /// Exact integral PLL output, Hz; also used as `clk_peri` by the firmware recipe.
    pub actual_cpu_hz: u32,
    /// Original SPI maximum request, Hz.
    pub requested_spi_hz: u32,
    /// Integer floor of `actual_cpu_hz / (cpsdvsr * (scr + 1))`, Hz.
    pub actual_spi_hz: u32,
    /// Validated PLL divider tuple used to produce the core/peripheral clock.
    pub pll: Pll,
    /// SPI prescaler register, an even integer from 2 through 254.
    pub cpsdvsr: u8,
    /// SPI serial clock rate register; the effective divisor is this value plus one.
    pub scr: u8,
    /// Regulator setpoint passed through from the selected recipe.
    pub voltage: Voltage,
    /// True only for named legacy 290 MHz, retaining its 290.4 MHz PLL behavior.
    pub legacy_rounding: bool,
    /// Reproducible neighboring SPI choices for UI explanation and correction.
    pub spi_neighbors: SpiNeighbors,
}

/// Resolution failure; no hardware or externally visible state has been changed.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockError, ClockSelection, CustomClock, Voltage, resolve};
///
/// let request = ClockSelection::custom(CustomClock {
///     cpu_hz: 132_000_000,
///     spi_max_hz: 66_000_001,
///     voltage: Voltage::V1_10,
/// });
/// assert_eq!(
///     resolve(request),
///     Err(ClockError::SpiAbovePeripheralLimit),
///     "one Hz above half"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ClockError {
    /// CPU request lies outside the inclusive 12–300 MHz admission range.
    CpuOutOfRange,
    /// SPI request lies outside the inclusive 1–75 MHz admission range.
    SpiOutOfRange,
    /// SPI request exceeds half the resolved `clk_peri` frequency.
    SpiAbovePeripheralLimit,
    /// No exact allowed PLL tuple exists; custom requests are never rounded.
    NoExactPll,
    /// Requested SPI rate would need a divisor beyond the register capacity.
    SpiTooLow,
    /// Checked intermediate arithmetic or integer conversion cannot be represented.
    ArithmeticOverflow,
    /// Zero, out-of-range or nonintegral divider configuration was encountered.
    InvalidDivider,
}

/// Pico 2 W crystal frequency in Hz; this resolver is not crystal-configurable.
const XOSC_HZ: u64 = 12_000_000;
/// Minimum admitted PLL VCO Hz, matching the vendored RP2350 HAL.
const VCO_MIN_HZ: u64 = 750_000_000;
/// Maximum admitted PLL VCO Hz, matching the vendored RP2350 HAL.
const VCO_MAX_HZ: u64 = 1_600_000_000;

/// Resolve `selection` into checked PLL/SPI values; return a recipe or [`ClockError`].
///
/// CPU requests must be exact except named legacy 290 MHz; SPI is rounded down by
/// the HAL's ceiling-divisor algorithm. The maximum SPI request is checked against
/// the actual peripheral clock, not its label. Pure and allocation-free; success
/// establishes representability, not voltage, panel timing or electrical safety.
///
/// # Errors
///
/// Returns [`ClockError`] for an out-of-range request, an inexact PLL, an SPI cap
/// above half the peripheral frequency or an unrepresentable register calculation.
/// Correct the request before building. No clock or voltage register is written.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockError, ClockSelection, CustomClock, Voltage, resolve};
///
/// let request = CustomClock {
///     cpu_hz: 140_000_000,
///     spi_max_hz: 23_333_333,
///     voltage: Voltage::V1_10,
/// };
/// let rate = resolve(ClockSelection::custom(request)).map(|clock| clock.actual_spi_hz);
/// assert_eq!(
///     rate,
///     Ok(17_500_000),
///     "a fractional excess requires the next divisor"
/// );
/// let invalid = CustomClock {
///     cpu_hz: 140_000_001,
///     ..request
/// };
/// assert_eq!(
///     resolve(ClockSelection::custom(invalid)),
///     Err(ClockError::NoExactPll),
///     "no rounding"
/// );
/// ```
#[inline]
pub fn resolve(selection: ClockSelection) -> Result<ResolvedClock, ClockError> {
    let CustomClock {
        cpu_hz,
        spi_max_hz,
        voltage,
    } = selection.requested();
    let legacy_rounding = selection.profile_id() == Some(ProfileId::Legacy290Spi72);
    if !(12_000_000..=300_000_000).contains(&cpu_hz) {
        return Err(ClockError::CpuOutOfRange);
    }
    if !(1_000_000..=75_000_000).contains(&spi_max_hz) {
        return Err(ClockError::SpiOutOfRange);
    }

    let pll = if legacy_rounding {
        Pll {
            refdiv: 1,
            fbdiv: 121,
            postdiv1: 5,
            postdiv2: 1,
        }
    } else {
        exact_pll(cpu_hz)?
    };
    let actual_cpu_hz = pll_output(pll)?;
    if !legacy_rounding && actual_cpu_hz != cpu_hz {
        return Err(ClockError::NoExactPll);
    }
    if spi_max_hz > actual_cpu_hz >> 1_u32 {
        return Err(ClockError::SpiAbovePeripheralLimit);
    }
    let (cpsdvsr, scr) = spi_dividers(actual_cpu_hz, spi_max_hz)?;
    let denominator = u32::from(cpsdvsr)
        .checked_mul(u32::from(scr) + 1)
        .ok_or(ClockError::ArithmeticOverflow)?;
    let actual_spi_hz = actual_cpu_hz
        .checked_div(denominator)
        .ok_or(ClockError::InvalidDivider)?;
    let spi_neighbors = spi_neighbors(actual_cpu_hz, spi_max_hz)?;
    Ok(ResolvedClock {
        requested_cpu_hz: cpu_hz,
        actual_cpu_hz,
        requested_spi_hz: spi_max_hz,
        actual_spi_hz,
        pll,
        cpsdvsr,
        scr,
        voltage,
        legacy_rounding,
        spi_neighbors,
    })
}

/// Return an exact PLL tuple for `cpu_hz`, or `NoExactPll` without rounding.
///
/// Search order is reference divisor 1 then 2, descending feedback and descending
/// post-dividers. Checked products avoid a truncated quotient appearing exact.
/// A custom 290 MHz request uses reference divisor 2 and feedback 145.
/// See [`exact_custom_290_uses_second_reference_divider_without_legacy_observation`][test].
///
/// # Errors
///
/// Rejects an impossible exact output, invalid reference divider or overflow.
/// Select another whole-Hz request before retrying.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn exact_pll(cpu_hz: u32) -> Result<Pll, ClockError> {
    for refdiv in [1_u8, 2] {
        let reference_hz = XOSC_HZ
            .checked_div(u64::from(refdiv))
            .ok_or(ClockError::InvalidDivider)?;
        if !(5_000_000..=800_000_000).contains(&reference_hz) {
            continue;
        }
        for fbdiv in (16_u16..=320).rev() {
            let vco_hz = reference_hz
                .checked_mul(u64::from(fbdiv))
                .ok_or(ClockError::ArithmeticOverflow)?;
            if !(VCO_MIN_HZ..=VCO_MAX_HZ).contains(&vco_hz) {
                continue;
            }
            for postdiv1 in (1_u8..=7).rev() {
                for postdiv2 in (1_u8..=postdiv1).rev() {
                    let output_product = u64::from(cpu_hz)
                        .checked_mul(u64::from(refdiv))
                        .and_then(|product| product.checked_mul(u64::from(postdiv1)))
                        .and_then(|product| product.checked_mul(u64::from(postdiv2)))
                        .ok_or(ClockError::ArithmeticOverflow)?;
                    let oscillator_product = XOSC_HZ
                        .checked_mul(u64::from(fbdiv))
                        .ok_or(ClockError::ArithmeticOverflow)?;
                    if oscillator_product == output_product {
                        return Ok(Pll {
                            refdiv,
                            fbdiv,
                            postdiv1,
                            postdiv2,
                        });
                    }
                }
            }
        }
    }
    Err(ClockError::NoExactPll)
}

/// Validate `pll` and return integral output Hz; reject invalid VCO/divisors/fractions.
///
/// Restricts reference divisors to the resolver's 1/2 search domain. Checked
/// arithmetic/conversion failures return `ArithmeticOverflow`; never programs a PLL.
/// The legacy tuple (1, 121, 5, 1) produces 290.4 MHz.
/// See [`named_profiles_match_independent_clock_table`][test].
///
/// # Errors
///
/// Returns `InvalidDivider` for invalid fields, VCO or fractional Hz and
/// `ArithmeticOverflow` if a product or result does not fit. Discard that tuple.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn pll_output(pll: Pll) -> Result<u32, ClockError> {
    if !(1..=2).contains(&pll.refdiv)
        || !(16..=320).contains(&pll.fbdiv)
        || !(1..=7).contains(&pll.postdiv1)
        || !(1..=pll.postdiv1).contains(&pll.postdiv2)
    {
        return Err(ClockError::InvalidDivider);
    }
    let reference_hz = XOSC_HZ
        .checked_div(u64::from(pll.refdiv))
        .ok_or(ClockError::InvalidDivider)?;
    if reference_hz < 5_000_000 {
        return Err(ClockError::InvalidDivider);
    }
    let vco_hz = reference_hz
        .checked_mul(u64::from(pll.fbdiv))
        .ok_or(ClockError::ArithmeticOverflow)?;
    if !(VCO_MIN_HZ..=VCO_MAX_HZ).contains(&vco_hz) {
        return Err(ClockError::InvalidDivider);
    }
    let divisor = u64::from(pll.postdiv1)
        .checked_mul(u64::from(pll.postdiv2))
        .ok_or(ClockError::ArithmeticOverflow)?;
    if !vco_hz.is_multiple_of(divisor) {
        return Err(ClockError::InvalidDivider);
    }
    let output_hz = vco_hz.checked_div(divisor).ok_or(ClockError::InvalidDivider)?;
    u32::try_from(output_hz).map_err(|_out_of_range| ClockError::ArithmeticOverflow)
}

/// Return the ceiling of `numerator` divided by `denominator`; a zero denominator is invalid.
///
/// A zero denominator is rejected even when the numerator is also zero.
/// See [`ceiling_rejects_zero_and_rounds_the_largest_ratio`][test].
///
/// # Errors
///
/// Rejects a zero denominator with `InvalidDivider` before division.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/src/resolve.rs
const fn ceil_div(
    numerator: u64,
    denominator: u64,
) -> Result<u64, ClockError> {
    if denominator == 0 {
        return Err(ClockError::InvalidDivider);
    }
    Ok(numerator.div_ceil(denominator))
}

/// Return `(CPSDVSR, SCR)` for `clk_peri_hz` and maximum `requested_hz`, both Hz.
///
/// Mirrors vendored Embassy `calc_prescs`: round ratios upward so the rational
/// output never exceeds the request. Reject zero clocks/requests, exhausted
/// register range or overflow instead of truncating a divisor into a register.
/// At 280 MHz and a 69 MHz cap the registers are (2, 2).
/// See [`spi_ceil_quantization_and_reproducible_neighbors`][test].
///
/// # Errors
///
/// Zero or invalid divisors, excessive division and arithmetic overflow reject
/// the request. Increase an unachievably low SPI limit before retrying.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn spi_dividers(
    clk_peri_hz: u32,
    requested_hz: u32,
) -> Result<(u8, u8), ClockError> {
    let double_request = u64::from(requested_hz)
        .checked_mul(2)
        .ok_or(ClockError::ArithmeticOverflow)?;
    let ratio = ceil_div(u64::from(clk_peri_hz), double_request)?;
    if ratio == 0 {
        return Err(ClockError::InvalidDivider);
    }
    if ratio > 127 * 256 {
        return Err(ClockError::SpiTooLow);
    }
    let half_prescaler = ceil_div(ratio, 256)?;
    let postdiv = if half_prescaler == 1 {
        ratio
    } else {
        ceil_div(ratio, half_prescaler)?
    };
    let prescaler = half_prescaler.checked_mul(2).ok_or(ClockError::ArithmeticOverflow)?;
    if !(2..=254).contains(&prescaler) || !(1..=256).contains(&postdiv) {
        return Err(ClockError::InvalidDivider);
    }
    let denominator = prescaler.checked_mul(postdiv).ok_or(ClockError::ArithmeticOverflow)?;
    if u64::from(clk_peri_hz)
        > u64::from(requested_hz)
            .checked_mul(denominator)
            .ok_or(ClockError::ArithmeticOverflow)?
    {
        return Err(ClockError::InvalidDivider);
    }
    let scr = postdiv.checked_sub(1).ok_or(ClockError::InvalidDivider)?;
    Ok((
        u8::try_from(prescaler).map_err(|_prescaler_too_large| ClockError::InvalidDivider)?,
        u8::try_from(scr).map_err(|_scr_too_large| ClockError::InvalidDivider)?,
    ))
}

/// Return checked `CPSDVSR * (SCR + 1)` for `rate`; callers supply validated fields.
///
/// Registers (2, 2) divide the source by six, even for fractional display rates.
/// See [`a_fractional_rate_above_request_stays_above_even_when_display_floor_matches`][test].
///
/// # Errors
///
/// An overflowing product returns `ArithmeticOverflow` and aborts comparison.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn rate_denominator(rate: SpiRate) -> Result<u64, ClockError> {
    u64::from(rate.cpsdvsr)
        .checked_mul(u64::from(rate.scr) + 1)
        .ok_or(ClockError::ArithmeticOverflow)
}

/// Return whether `left` is faster than `right` under common `cpu_hz` clock Hz.
///
/// Cross-products preserve fractional ordering; displayed integer Hz can be equal.
/// Callers supply admitted divider rates; checked multiplication can return overflow.
/// With 140 MHz, divisor six is faster than eight even under a 23,333,333 Hz cap.
/// See [`a_fractional_rate_above_request_stays_above_even_when_display_floor_matches`][test].
///
/// # Errors
///
/// An overflowing cross-product returns `ArithmeticOverflow` instead of a ranking.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn rate_is_faster(
    cpu_hz: u32,
    left: SpiRate,
    right: SpiRate,
) -> Result<bool, ClockError> {
    let left_product = u64::from(cpu_hz)
        .checked_mul(rate_denominator(right)?)
        .ok_or(ClockError::ArithmeticOverflow)?;
    let right_product = u64::from(cpu_hz)
        .checked_mul(rate_denominator(left)?)
        .ok_or(ClockError::ArithmeticOverflow)?;
    Ok(left_product > right_product)
}

/// Return nearest reproducible SPI neighbors for `cpu_hz` and `requested_hz`, in Hz.
///
/// Enumerates at most 256 second divisors under public 1–75 MHz request limits.
/// Each witness is fed back through the HAL-matching selector before acceptance;
/// comparisons use rational rates, never the floored display Hz. Propagates
/// arithmetic/divider errors; absence on either side is represented by `None`.
/// At 280 MHz, a 69 MHz cap lies between the rates for divisors six and four.
/// See [`spi_ceil_quantization_and_reproducible_neighbors`][test].
///
/// # Errors
///
/// Returns a divider or arithmetic error if a candidate cannot be evaluated.
/// The caller must discard the entire incomplete pair.
///
/// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
fn spi_neighbors(
    cpu_hz: u32,
    requested_hz: u32,
) -> Result<SpiNeighbors, ClockError> {
    let mut neighbors = SpiNeighbors {
        below_or_equal: None,
        above: None,
    };
    let maximum_request = min(75_000_000, cpu_hz >> 1_u32);
    // Under the public 1 MHz minimum and 300 MHz CPU maximum, Embassy always
    // chooses CPSDVSR=2. Enumerate its possible SCR values, retaining only
    // those reproducible by an allowed integer request.
    for postdiv in 1_u16..=256 {
        let denominator = u64::from(postdiv)
            .checked_mul(2)
            .ok_or(ClockError::ArithmeticOverflow)?;
        let witness = ceil_div(u64::from(cpu_hz), denominator)?.max(1_000_000);
        if witness > u64::from(maximum_request) {
            continue;
        }
        let request_hz = u32::try_from(witness).map_err(|_out_of_range| ClockError::ArithmeticOverflow)?;
        let (cpsdvsr, scr) = spi_dividers(cpu_hz, request_hz)?;
        if cpsdvsr != 2 || u16::from(scr) + 1 != postdiv {
            continue;
        }
        let floor_hz = u64::from(cpu_hz)
            .checked_div(denominator)
            .ok_or(ClockError::InvalidDivider)?;
        let rate = SpiRate {
            request_hz,
            actual_hz: u32::try_from(floor_hz).map_err(|_out_of_range| ClockError::ArithmeticOverflow)?,
            cpsdvsr,
            scr,
        };
        let at_or_below = u64::from(cpu_hz)
            <= u64::from(requested_hz)
                .checked_mul(denominator)
                .ok_or(ClockError::ArithmeticOverflow)?;
        if at_or_below {
            let replace = match neighbors.below_or_equal {
                Some(previous) => rate_is_faster(cpu_hz, rate, previous)?,
                None => true,
            };
            if replace {
                neighbors.below_or_equal = Some(rate);
            }
        } else {
            let replace = match neighbors.above {
                Some(previous) => rate_is_faster(cpu_hz, previous, rate)?,
                None => true,
            };
            if replace {
                neighbors.above = Some(rate);
            }
        }
    }
    Ok(neighbors)
}

/// Boundary cases below the public request limits exercise the register arithmetic.
#[cfg(test)]
mod tests {
    use super::{ClockError, ceil_div, spi_dividers};

    /// Reject a zero divisor before division and round the largest odd numerator upward.
    ///
    /// # Panics
    ///
    /// Panics if zero is accepted or rounding overflows an intermediate sum.
    #[test]
    fn ceiling_rejects_zero_and_rounds_the_largest_ratio() {
        assert_eq!(ceil_div(0, 0), Err(ClockError::InvalidDivider), "zero denominator");
        assert_eq!(ceil_div(u64::MAX, 1), Ok(u64::MAX), "largest exact quotient");
        assert_eq!(
            ceil_div(u64::MAX, 2),
            Ok(1_u64 << 63_u32),
            "round up without adding to the input"
        );
    }

    /// A 2307 Hz cap selects divisor 254 times 256; reducing the cap by one Hz fails.
    ///
    /// # Panics
    ///
    /// Panics if the register boundary differs from the vendored Embassy divider.
    #[test]
    fn last_serial_divisor_precedes_unrepresentable_rate() {
        assert_eq!(spi_dividers(150_000_000, 2307), Ok((254, 255)), "slowest legal divider");
        assert_eq!(
            spi_dividers(150_000_000, 2306),
            Err(ClockError::SpiTooLow),
            "one Hz too low"
        );
    }
}
