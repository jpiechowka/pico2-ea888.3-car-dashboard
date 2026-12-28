//! Bounded presentation and validity shared by both diagnostic firmware routes.
//! Capacity-erased string views share formatting code while retaining each buffer's bound.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::diagnostic_values::{WorkObservation, work_text};
//!
//! let observed = WorkObservation {
//!     at_us: Some(50),
//!     work_tenths: Some(125),
//!     stack_bytes: None,
//! };
//! assert_eq!(
//!     work_text(observed.work(50)).as_str(),
//!     "12.5%",
//!     "fresh percent"
//! );
//! assert_eq!(
//!     work_text(observed.work(49)).as_str(),
//!     "--",
//!     "future timestamp"
//! );
//! ```

use core::fmt::Write as _;

use heapless::String;
use num_traits::ToPrimitive as _;

use crate::cpu_math::checked_utilization;
use crate::widgets::cell_text::label;

/// Inclusive maximum age of a work/rate observation, in microseconds.
pub const FRESH_US: u64 = 2_000_000;

/// Returns whether monotonic `now_us` is at/after observation `at_us` and no more
/// than two seconds later; both are microseconds in the same timebase.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::{FRESH_US, fresh};
///
/// assert!(fresh(0, FRESH_US), "inclusive expiry boundary");
/// assert!(!fresh(1, 0), "reversed time");
/// assert!(!fresh(0, 2_000_001), "expired");
/// ```
#[inline]
#[must_use = "only publish observations inside the freshness window"]
pub const fn fresh(
    at_us: u64,
    now_us: u64,
) -> bool {
    now_us >= at_us && now_us.abs_diff(at_us) <= FRESH_US
}

/// Copy under one cross-core lock. Stack is a lifetime observed maximum;
/// work refers only to the timestamped window and must expire independently.
#[derive(Clone, Copy, Debug)]
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::WorkObservation;
///
/// let work = WorkObservation {
///     at_us: Some(0),
///     work_tenths: Some(0),
///     stack_bytes: Some(20),
/// };
/// assert_eq!(work.work(0), Some(0), "measured zero");
/// assert_eq!(work.work(2_000_001), None, "work expired");
/// assert_eq!(work.stack_bytes, Some(20), "stack sample does not expire");
/// ```
pub struct WorkObservation {
    /// End/publication timestamp of the instrumented window, or unavailable.
    pub at_us: Option<u64>,
    /// Work in tenths-percent, valid only in 0..=1000 with a fresh timestamp.
    pub work_tenths: Option<u32>,
    /// Lifetime maximum observed stack bytes; independently available, not expiring.
    pub stack_bytes: Option<u32>,
}
impl WorkObservation {
    /// No timestamp, work fraction or stack evidence; distinct from measured zero.
    pub const EMPTY: Self = Self {
        at_us: None,
        work_tenths: None,
        stack_bytes: None,
    };

    /// Returns work tenths-percent at monotonic `now_us` microseconds, or `None`
    /// for absent/expired/future timestamps, missing work or values above 1000.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostic_values::WorkObservation;
    ///
    /// let sample = WorkObservation {
    ///     at_us: Some(0),
    ///     work_tenths: Some(1001),
    ///     stack_bytes: None,
    /// };
    /// assert_eq!(sample.work(0), None, "over 100%");
    /// assert_eq!(WorkObservation::EMPTY.work(0), None, "no data");
    /// ```
    #[inline]
    #[must_use = "work can expire independently of stack observations"]
    pub fn work(
        self,
        now_us: u64,
    ) -> Option<u32> {
        fresh(self.at_us?, now_us)
            .then_some(self.work_tenths?)
            .filter(|&tenths| tenths <= 1000)
    }
}

/// One completed UI iteration. Publish this value only after waits/maintenance
/// decisions so a discarded render cannot replace just the cycle numerator.
#[derive(Clone, Copy, Debug)]
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::FrameWorkObservation;
///
/// let frame = FrameWorkObservation::new(1_000_000, 150_000_000, Some(15_000_000), 1_000_000);
/// assert_eq!(frame.work(1_000_000), Some(100), "10 percent");
/// assert_eq!(frame.cycles(1_000_000), Some(15_000_000), "matching frame");
/// assert_eq!(frame.cycles(3_000_001), None, "expired count");
/// ```
pub struct FrameWorkObservation {
    /// Shared timestamp and instrumented fraction for this completed iteration.
    work: WorkObservation,
    /// Cycle count if representable in `u32`; availability also depends on work.
    cycles: Option<u32>,
}
impl FrameWorkObservation {
    /// Unavailable frame observation, used until a complete iteration publishes.
    pub const EMPTY: Self = Self {
        work: WorkObservation::EMPTY,
        cycles: None,
    };

    /// Returns coherent frame metadata at `at_us` (monotonic microseconds), using
    /// configured `cpu_hz`, optional active `cycles` and total `elapsed_us`.
    /// Invalid arithmetic leaves work unavailable; a count above `u32::MAX` leaves
    /// cycles unavailable even if work is valid. Does not measure any hardware.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostic_values::FrameWorkObservation;
    ///
    /// let frame = FrameWorkObservation::new(8, 0, Some(1), 8);
    /// assert_eq!(frame.work(8), None, "unknown configured clock");
    /// assert_eq!(frame.cycles(8), None, "reject whole observation");
    /// ```
    #[inline]
    #[must_use = "publish work and cycles together"]
    pub fn new(
        at_us: u64,
        cpu_hz: u32,
        cycles: Option<u64>,
        elapsed_us: u64,
    ) -> Self {
        Self {
            work: WorkObservation {
                at_us: Some(at_us),
                work_tenths: cycles.and_then(|value| checked_utilization(cpu_hz, value, elapsed_us)),
                stack_bytes: None,
            },
            cycles: cycles.and_then(|value| u32::try_from(value).ok()),
        }
    }

    /// Returns fresh instrumented work tenths-percent at `now_us` microseconds,
    /// or `None` when unavailable, expired or future-dated.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostic_values::FrameWorkObservation;
    ///
    /// let frame = FrameWorkObservation::new(4, 150_000_000, Some(300), 4);
    /// assert_eq!(frame.work(4), Some(500), "50% measured work");
    /// assert_eq!(frame.work(3), None, "future timestamp");
    /// ```
    #[inline]
    #[must_use = "check work availability before displaying the fraction"]
    pub fn work(
        self,
        now_us: u64,
    ) -> Option<u32> {
        self.work.work(now_us)
    }

    /// Returns the recorded cycle count only while work is valid/fresh at
    /// `now_us` microseconds; `None` also covers counts too wide for `u32`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostic_values::FrameWorkObservation;
    ///
    /// let frame = FrameWorkObservation::new(10, 150_000_000, Some(0), 10);
    /// assert_eq!(frame.cycles(10), Some(0), "measured idle");
    /// assert_eq!(FrameWorkObservation::EMPTY.cycles(10), None, "no frame");
    /// ```
    #[inline]
    #[must_use = "an unrepresentable or expired cycle count is unavailable"]
    pub fn cycles(
        self,
        now_us: u64,
    ) -> Option<u32> {
        self.work(now_us).and(self.cycles)
    }
}

/// RP2350 SSP divider metadata, not a physical measurement. CPSDVSR must be
/// even in 2..=254; SCR encodes an additional divisor in 1..=256.
///
/// Returns integer hertz from configured `peripheral_hz`, raw prescaler `cpsdvsr`
/// and serial-rate field `scr`, flooring division; `None` for invalid prescaler
/// or a zero resulting rate. See the SPI register definitions in the
/// [RP2350 datasheet](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf).
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::spi_clock_hz;
///
/// assert_eq!(
///     spi_clock_hz(280_000_000, 2, 1),
///     Some(70_000_000),
///     "divide clock by four"
/// );
/// assert_eq!(spi_clock_hz(280_000_000, 3, 1), None, "odd prescaler");
/// ```
#[inline]
#[must_use = "invalid divider fields have no configured rate"]
pub fn spi_clock_hz(
    peripheral_hz: u32,
    cpsdvsr: u8,
    scr: u8,
) -> Option<u32> {
    if cpsdvsr < 2 || !cpsdvsr.is_multiple_of(2) {
        return None;
    }
    // Even prescaler in 2..=254 times 1..=256 fits u32 and cannot be zero.
    let divisor = u32::from(cpsdvsr).strict_mul(u32::from(scr).strict_add(1));
    let hz = peripheral_hz.strict_div(divisor);
    (hz != 0).then_some(hz)
}

/// Returns whether byte usage `used` fits a nonzero region of `total` bytes
/// in the 512 KiB arena. An excess of a single byte is rejected even when
/// rounded values match.
///
/// See [`memory_rounding_preserves_order_and_rejects_invalid_bounds`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/diagnostic_values.rs).
pub(crate) const fn valid_memory(
    used: u32,
    total: u32,
) -> bool {
    total > 0 && used <= total && total <= 512 * 1024
}

/// Rounded KiB for a checked pair; rounding cannot reverse used <= capacity.
///
/// Returns `(used, total)` in KiB rounded up independently from byte inputs
/// `used` and `total`, or `None` unless 0 <= used <= total <=512 KiB and total >0.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::memory_kib;
///
/// assert_eq!(memory_kib(1025, 2048), Some((2, 2)), "round upward");
/// assert_eq!(memory_kib(1025, 1024), None, "reject before rounding");
/// ```
#[inline]
#[must_use = "invalid memory ranges have no displayable size"]
pub fn memory_kib(
    used: u32,
    total: u32,
) -> Option<(u32, u32)> {
    valid_memory(used, total).then_some((used.div_ceil(1024), total.div_ceil(1024)))
}

/// Returns the tenths-percent `value` as `0.0%` to `100.0%` in an eight-byte buffer.
///
/// Missing or out-of-range observations and formatting failures produce `--`.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::work_text;
///
/// assert_eq!(work_text(Some(999)).as_str(), "99.9%", "one decimal");
/// assert_eq!(work_text(Some(1001)).as_str(), "--", "range exceeded");
/// ```
#[inline]
#[must_use = "render the percent label or its missing marker"]
pub fn work_text(value: Option<u32>) -> String<8> {
    let Some(tenths) = value.filter(|&work| work <= 1000) else {
        return label("--");
    };
    decimal(tenths, "%")
}

/// Returns nonnegative completion rate `value` with one decimal place in eight bytes.
///
/// Values below 1000 round by adding half a tenth after scaling, so the last
/// displayable interval includes `1000.0`. Larger finite values show `>999`.
/// Negative, nonfinite, missing or unrepresentable rates and format errors show `--`.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostic_values::rate_text;
///
/// assert_eq!(rate_text(Some(19.96)).as_str(), "20.0", "round up");
/// assert_eq!(rate_text(Some(f32::NAN)).as_str(), "--", "no observation");
/// ```
#[inline]
#[must_use = "render the rate label or its missing marker"]
pub fn rate_text(value: Option<f32>) -> String<8> {
    let Some(rate) = value.filter(|rate| rate.is_finite() && *rate >= 0.0) else {
        return label("--");
    };
    if rate >= 1000.0 {
        return label(">999");
    }
    // Preserve the binary32 multiply and addition before checked truncation.
    (rate * 10.0 + 0.5)
        .to_u32()
        .map_or_else(|| label("--"), |tenths| decimal(tenths, ""))
}

/// Returns `tenths` with one fractional digit and ASCII `suffix`. Discards any
/// partial text and returns `--` if it exceeds eight bytes.
///
/// The longest rate is `1000.0` in [`text_preserves_rounding_boundaries_and_unavailable_extremes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/profiling/diagnostic_values.rs).
fn decimal(
    tenths: u32,
    suffix: &str,
) -> String<8> {
    let mut out = String::new();
    let whole = tenths.strict_div(10);
    let digit = tenths.rem_euclid(10);
    if write!(out.as_mut_view(), "{whole}.{digit}{suffix}").is_err() {
        return label("--");
    }
    out
}

#[cfg(test)]
/// Formatting boundaries retain unavailable states and rounded decimal values.
mod tests {
    use super::{decimal, rate_text, work_text};

    /// Rounding across the display threshold and invalid extremes never truncate or look like zero.
    ///
    /// # Panics
    /// Fails for a changed label or a partial value exposed after an overflow.
    #[test]
    fn text_preserves_rounding_boundaries_and_unavailable_extremes() {
        assert_eq!(decimal(u32::MAX, "%").as_str(), "--", "no partial label");
        for (value, expected) in [
            (None, "--"),
            (Some(f32::MIN), "--"),
            (Some(f32::NEG_INFINITY), "--"),
            (Some(f32::NAN), "--"),
            (Some(-0.0), "0.0"),
            (Some(999.94), "999.9"),
            (Some(999.99), "1000.0"),
            (Some(1000.0), ">999"),
            (Some(f32::MAX), ">999"),
        ] {
            assert_eq!(rate_text(value).as_str(), expected);
        }
        for (value, expected) in [
            (None, "--"),
            (Some(0), "0.0%"),
            (Some(1000), "100.0%"),
            (Some(u32::MAX), "--"),
        ] {
            assert_eq!(work_text(value).as_str(), expected);
        }
    }
}
