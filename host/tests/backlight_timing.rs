#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Backlight divider/duty arithmetic at supported clocks; host calculations are not measured PWM.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Evaluate PWM divisors and minimum active pulses across the clock catalogue.
    use dashboard_host_validation::config::backlight::{PWM_TOP, brightness_compare, pwm_divider, pwm_frequency_hz};

    use super::checks::{Checked as _, check, check_eq};

    /// Checks actual integer divider and achieved frequency, preserving fractional-MHz profile differences.
    ///
    /// # Errors
    /// Returns an error on a clock profile or divider that fails to reproduce PWM timing.
    #[test]
    fn actual_clock_profiles_preserve_divider_policy_and_truthful_frequency() -> Result<(), String> {
        for (clock_hz, expected_divider, expected_hz) in [
            (132_000_000, 13, 1015),
            (140_000_000, 14, 1000),
            (150_000_000, 15, 1000),
            (250_000_000, 25, 1000),
            (280_000_000, 28, 1000),
            (290_000_000, 29, 1000),
            (290_400_000, 29, 1001),
            (300_000_000, 30, 1000),
        ] {
            let divider = pwm_divider(clock_hz).ok_or("supported clock")?;
            check_eq!(divider, expected_divider);
            check_eq!(pwm_frequency_hz(clock_hz, divider), expected_hz);
        }
        Ok(())
    }

    /// Zero/full brightness map to zero/always-high compare, all percent steps increase duty and excess values clamp.
    ///
    /// # Panics
    /// Fails if off produces a pulse or higher brightness reduces duty.
    #[test]
    fn backlight_is_truly_off_and_remains_monotonic() {
        assert_eq!(brightness_compare(0), 0);
        assert_eq!(brightness_compare(100), PWM_TOP + 1);
        let mut previous = 0;
        for percent in 1..=100 {
            let compare = brightness_compare(percent);
            assert!(compare > previous, "brightness {percent} must increase duty");
            previous = compare;
        }
        assert_eq!(brightness_compare(255), PWM_TOP + 1);
    }

    /// Calculated one-percent pulses remain at least 1000ns and frequency at most 150kHz for the enumerated clocks.
    ///
    /// # Errors
    /// Returns an error on an active pulse shorter than the driver minimum.
    #[test]
    fn supported_pwm_pulses_meet_driver_minimum_on_time() -> Result<(), String> {
        for clock_hz in [
            132_000_000,
            140_000_000,
            150_000_000,
            250_000_000,
            280_000_000,
            290_000_000,
            290_400_000,
            300_000_000,
        ] {
            let divider = pwm_divider(clock_hz).checked()?;
            let frequency_hz = pwm_frequency_hz(clock_hz, divider);
            check!(frequency_hz <= 150_000);
            let min_high_ns = 1_000_000_000_u64
                .strict_mul(u64::from(brightness_compare(1)))
                .checked_div(u64::from(frequency_hz).strict_mul(u64::from(PWM_TOP + 1)))
                .checked()?;
            check!(min_high_ns >= 1_000, "{clock_hz} Hz: {min_high_ns} ns");
        }
        Ok(())
    }
}
