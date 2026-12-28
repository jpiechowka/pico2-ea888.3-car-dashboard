//! Convert bounded DWT segments to work over a matching wall-time window.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::cpu_math::{CycleWindow, checked_segment};
//!
//! let mut work = CycleWindow::new();
//! work.record(checked_segment(150_000_000, 20, 15_020, 100));
//! assert_eq!(
//!     work.finish(150_000_000, 200),
//!     Some(500),
//!     "half of the interval"
//! );
//! ```

/// Initialization evidence only; this does not calibrate the physical clock.
///
/// Returns true if `control` (DWT CTRL) has CYCCNTENA and lacks NOCYCCNT,
/// `demcr` enables trace, and raw `start`/`end` `CYCCNT` samples differ. Later
/// disable/reset by a debugger is not detected. See the
/// [Arm DWT register model](https://arm-software.github.io/CMSIS_6/v6.0.0/Core/structDWT__Type.html).
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::cycle_counter_available;
///
/// let trace = 1_u32 << 24_u32;
/// assert!(
///     cycle_counter_available(1, trace, 6, 8),
///     "enabled and advancing"
/// );
/// assert!(!cycle_counter_available(1, trace, 6, 6), "stationary");
/// ```
#[inline]
#[must_use = "check the counter before starting a segment"]
pub const fn cycle_counter_available(
    control: u32,
    demcr: u32,
    start: u32,
    end: u32,
) -> bool {
    control & (1 << 25) == 0 && control & 1 != 0 && demcr & (1 << 24) != 0 && end != start
}

/// Returns the two-second cycle bound for configured `freq_hz`, saturated at
/// `u32::MAX`, or `None` for unknown/zero frequency. This is not clock measurement.
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::sanity_cycles;
///
/// assert_eq!(
///     sanity_cycles(280_000_000),
///     Some(560_000_000),
///     "two seconds at the selected clock"
/// );
/// assert_eq!(
///     sanity_cycles(u32::MAX),
///     Some(u32::MAX),
///     "upper bound saturates"
/// );
/// assert_eq!(sanity_cycles(0), None, "clock unavailable");
/// ```
#[inline]
#[must_use = "zero frequency has no safe segment bound"]
pub const fn sanity_cycles(freq_hz: u32) -> Option<u32> {
    if freq_hz == 0 {
        return None;
    }
    Some(freq_hz.saturating_mul(2))
}

/// Returns the wrapping cycle difference from `start` to `end` at configured
/// `freq_hz`, or `None` for zero frequency, `elapsed_us` >2 seconds or a delta
/// exceeding two seconds of cycles.
///
/// `elapsed_us` is monotonic wall microseconds.
/// At supported <=300 MHz clocks the wall guard excludes a whole revolution;
/// arbitrary higher frequencies are not wrap-qualified. Counter availability
/// and absence of resets are caller preconditions, not checked here.
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::checked_segment;
///
/// assert_eq!(
///     checked_segment(150_000_000, u32::MAX, 1, 1),
///     Some(2),
///     "single wrap"
/// );
/// assert_eq!(
///     checked_segment(150_000_000, 0, 0, 2_000_001),
///     None,
///     "time bound is inclusive"
/// );
/// ```
#[inline]
#[must_use = "a rejected segment invalidates the work window"]
pub fn checked_segment(
    freq_hz: u32,
    start: u32,
    end: u32,
    elapsed_us: u64,
) -> Option<u64> {
    let maximum = sanity_cycles(freq_hz)?;
    let cycles = end.wrapping_sub(start);
    (elapsed_us <= 2_000_000 && cycles <= maximum).then_some(u64::from(cycles))
}

/// Returns instrumented work in tenths of percent, clamped to 0..=1000, from
/// `cycles` over `elapsed_us` microseconds at configured `freq_hz`.
///
/// Returns `None`
/// for arithmetic overflow or <1 expected cycle (including zero frequency/time).
/// Includes interrupts counted in segments; it is not whole-core utilization.
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::checked_utilization;
///
/// assert_eq!(
///     checked_utilization(150_000_000, 150, 2),
///     Some(500),
///     "one microsecond of work in two"
/// );
/// assert_eq!(checked_utilization(0, 0, 2), None, "unknown frequency");
/// assert_eq!(
///     checked_utilization(1, u64::MAX, 1_000_000),
///     None,
///     "scaling overflow"
/// );
/// ```
#[inline]
#[must_use = "an unavailable work fraction is distinct from idle"]
pub fn checked_utilization(
    freq_hz: u32,
    cycles: u64,
    elapsed_us: u64,
) -> Option<u32> {
    let expected = u64::from(freq_hz).checked_mul(elapsed_us)?.strict_div(1_000_000);
    let tenths = cycles.checked_mul(1000)?.checked_div(expected)?;
    u32::try_from(tenths.min(1000)).ok()
}

/// A rejected segment invalidates the complete window, never becoming idle.
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::CycleWindow;
///
/// let mut work = CycleWindow::default();
/// work.record(Some(100));
/// work.record(None);
/// assert_eq!(work.finish(1_000_000, 500), None, "missing segment");
/// ```
#[derive(Debug)]
pub struct CycleWindow(
    /// Checked cycle sum, or unavailable after any invalid/overflowing segment.
    Option<u64>,
);
impl Default for CycleWindow {
    /// Returns an empty valid cycle sum.
    ///
    /// An invalid segment poisons only one window in
    /// [`invalid_cycles_poison_only_the_current_window_and_do_not_become_idle`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/diagnostic_values.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl CycleWindow {
    /// Returns a valid zero-cycle accumulator; no hardware observation is made.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cpu_math::CycleWindow;
    ///
    /// let mut work = CycleWindow::new();
    /// assert_eq!(work.finish(1_000_000, 500), Some(0), "idle window");
    /// ```
    #[inline]
    #[must_use = "record segments in the returned window"]
    pub const fn new() -> Self { Self(Some(0)) }

    /// Adds optional `cycles` to the current sum. Missing input or addition
    /// overflow invalidates the whole window until [`Self::finish`] resets it.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cpu_math::CycleWindow;
    ///
    /// let mut work = CycleWindow::new();
    /// work.record(Some(u64::MAX));
    /// work.record(Some(1));
    /// assert_eq!(work.finish(1_000_000, 500), None, "overflow");
    /// ```
    #[inline]
    pub fn record(
        &mut self,
        cycles: Option<u64>,
    ) {
        self.0 = self.0.zip(cycles).and_then(|(total, next)| total.checked_add(next));
    }

    /// Returns work tenths-percent for `elapsed_us` microseconds at `freq_hz`,
    /// or `None` for an invalid sum/arithmetic. Always resets to a valid zero sum,
    /// including on failure; caller supplies the complete window's elapsed time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cpu_math::CycleWindow;
    ///
    /// let mut work = CycleWindow::new();
    /// work.record(Some(10));
    /// assert_eq!(work.finish(0, 100), None, "zero frequency");
    /// assert_eq!(work.finish(1_000_000, 100), Some(0), "fresh accumulation");
    /// ```
    #[inline]
    pub fn finish(
        &mut self,
        freq_hz: u32,
        elapsed_us: u64,
    ) -> Option<u32> {
        let cycles = self.0.replace(0);
        checked_utilization(freq_hz, cycles?, elapsed_us)
    }
}

/// CPU use in tenths of percent, bounded to 0..=1000.
///
/// Returns the clamped fraction of `cycles_used` over `elapsed_us` microseconds
/// at configured `freq_hz`; a denominator below one cycle returns zero. This
/// legacy arithmetic conflates unavailable timing with idle; use
/// [`checked_utilization`] where availability matters.
///
/// # Examples
///
/// ```
/// use dashboard_core::cpu_math::utilization;
///
/// assert_eq!(utilization(150_000_000, 75, 1), 500, "half busy");
/// assert_eq!(utilization(0, 75, 1), 0, "legacy fallback");
/// ```
#[inline]
#[must_use = "the legacy percentage has no side effects"]
pub fn utilization(
    freq_hz: u32,
    cycles_used: u32,
    elapsed_us: u32,
) -> u32 {
    // At most (2^32 - 1)^2 clock ticks and (2^32 - 1) * 1000 scaled cycles.
    // Only a zero denominator can give None for these narrower legacy inputs.
    checked_utilization(freq_hz, u64::from(cycles_used), u64::from(elapsed_us)).unwrap_or(0)
}

/// Splitting a window would duplicate accepted cycles and its invalidation history.
impl !Copy for CycleWindow {}
