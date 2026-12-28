//! Clock-derived PWM settings for the PIM715 backlight enable pin.
//!
//! The [RP2350 PWM slice](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html#hardware_pwm)
//! counts through TOP inclusively. The dashboard uses integer division and free-running mode.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::config::backlight::{pwm_divider, pwm_frequency_hz};
//!
//! let divider = pwm_divider(132_000_000);
//! let hz = divider.map(|value| pwm_frequency_hz(132_000_000, value));
//! assert_eq!(
//!     hz,
//!     Some(1015),
//!     "the achieved carrier differs from the target"
//! );
//! ```

/// Inclusive PWM counter top; a compare of TOP+1 represents full duty.
pub const PWM_TOP: u16 = 9_999;
/// Nominal PWM carrier frequency in hertz, approximated by an integer divider.
pub const PWM_TARGET_HZ: u32 = 1_000;
/// System-clock hertz required for divider one at the requested carrier frequency.
const PERIOD_CLOCKS: u64 = u64::from(PWM_TOP).strict_add(1).strict_mul(u64::from(PWM_TARGET_HZ));

/// Select an integer PWM divider from the configured system clock.
///
/// Target 1 kHz. A 132 MHz clock yields 1015 Hz and 290.4 MHz yields 1001 Hz
/// in the integer diagnostic; this does not measure physical PWM output.
/// Returns the nearest divider in 1..=255 for actual `clk_sys_hz`, rounding ties
/// upward, or `None` when the rounded value is zero or cannot fit in `u8`.
///
/// # Examples
///
/// ```
/// use dashboard_core::config::backlight::pwm_divider;
///
/// assert_eq!(pwm_divider(150_000_000), Some(15), "stock clock");
/// assert_eq!(pwm_divider(4_999_999), None, "nearest divider is zero");
/// assert_eq!(pwm_divider(5_000_000), Some(1), "half rounds up");
/// ```
#[inline]
#[must_use = "reject an unsupported clock before configuring PWM"]
pub fn pwm_divider(clk_sys_hz: u32) -> Option<u8> {
    let rounded = u64::from(clk_sys_hz)
        .strict_add(PERIOD_CLOCKS.strict_div(2))
        .strict_div(PERIOD_CLOCKS);
    u8::try_from(rounded).ok().filter(|divider| *divider != 0)
}

/// Returns truncated carrier hertz from actual `clk_sys_hz`, integer `divider` and
/// TOP+1 counter period; zero divider returns unavailable sentinel zero.
///
/// # Examples
///
/// ```
/// use dashboard_core::config::backlight::pwm_frequency_hz;
///
/// assert_eq!(pwm_frequency_hz(280_000_000, 28), 1000, "integer divider");
/// assert_eq!(pwm_frequency_hz(280_000_000, 0), 0, "no divider");
/// ```
#[inline]
#[must_use = "use the integer carrier for diagnostics"]
pub const fn pwm_frequency_hz(
    clk_sys_hz: u32,
    divider: u8,
) -> u32 {
    if divider == 0 {
        return 0;
    }
    // The largest divisor is 255 * 10_000 and zero was handled above.
    clk_sys_hz.strict_div(u32::from(divider).strict_mul(u32::from(PWM_TOP).strict_add(1)))
}

/// Returns PWM ticks for the legacy Debug slider `percent`, clamped to 100.
///
/// Zero disables output. Each nonzero slider step adds exactly 55 ticks to
/// a 4500-tick base. This maps 1..=100 to 4555..=10000 ticks, independent
/// of the exact half-duty Dashboard preset.
///
/// # Examples
///
/// ```
/// use dashboard_core::config::backlight::brightness_compare;
///
/// assert_eq!(brightness_compare(0), 0, "off");
/// assert_eq!(brightness_compare(1), 4555, "first visible step");
/// assert_eq!(brightness_compare(255), 10_000, "clamp above 100");
/// ```
#[inline]
#[must_use = "apply the returned compare ticks to the selected channel"]
pub const fn brightness_compare(percent: u8) -> u16 {
    if percent == 0 {
        return 0;
    }
    let limited = if percent > 100 { 100 } else { percent };
    4500_u16.strict_add(u16::from(limited).strict_mul(55))
}
