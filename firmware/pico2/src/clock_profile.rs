//! Generated clock selection; register metadata does not measure physical clocks.
//!
//! # Examples
//!
//! ```
//! use dashboard_pico2::clock_profile::{ACTUAL_CPU_HZ, PLL};
//!
//! assert_eq!(
//!     PLL.output_frequency(12_000_000),
//!     ACTUAL_CPU_HZ,
//!     "resolved PLL frequency"
//! );
//! ```
use embassy_rp::clocks::{ClockConfig, CoreVoltage, PllConfig};

include!(concat!(env!("OUT_DIR"), "/clock_profile.rs"));

/// Return the generated system PLL and core voltage using the board's 12 MHz crystal.
///
/// Preserve the HAL crystal tree, including the USB PLL and peripheral clock source.
/// Only subsequent HAL initialization applies the settings. An Expert selection
/// does not establish electrical or thermal safety.
///
/// # Panics
/// Panic if the generated PLL violates the pinned HAL bounds or the crystal
/// constructor fails to supply its oscillator configuration.
///
/// # Examples
///
/// ```
/// use dashboard_pico2::clock_profile::{ACTUAL_CPU_HZ, CORE_VOLTAGE, clock_config};
/// let clocks = clock_config();
/// assert_eq!(clocks.core_voltage, CORE_VOLTAGE, "regulator selection");
/// let rate = clocks
///     .xosc
///     .and_then(|source| source.sys_pll.map(|pll| pll.output_frequency(source.hz)));
/// assert_eq!(rate, Some(ACTUAL_CPU_HZ), "configured system clock");
/// ```
#[inline]
#[must_use = "Pass the checked clock tree to the HAL initializer."]
pub fn clock_config() -> ClockConfig {
    assert!(
        PLL.is_valid(12_000_000),
        "generated PLL must meet pinned HAL constraints"
    );
    let mut clocks = ClockConfig::crystal(12_000_000);
    if let Some(xosc) = clocks.xosc.as_mut() {
        xosc.sys_pll = Some(PLL);
    }
    assert!(clocks.xosc.is_some(), "crystal initializer has XOSC");
    clocks.core_voltage = CORE_VOLTAGE;
    clocks
}
