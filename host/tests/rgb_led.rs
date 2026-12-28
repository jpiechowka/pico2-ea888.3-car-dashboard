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
//! Host checks for the real inverted-output RGB compare calculation, without PWM hardware.
/// Firmware driver with ARM hardware ownership excluded by its target guard.
#[path = "../../firmware/pico2/src/drivers/rgb_led.rs"]
pub mod rgb_led;

#[cfg(test)]
mod tests {
    //! Verify the active-low PWM endpoints of each indicator channel.
    use dashboard_core::status_led::LedDuty;

    use super::rgb_led;
    /// Each channel independently preserves duty and saturates at TOP+1; inversion belongs to owned hardware
    /// configuration.
    ///
    /// # Panics
    /// Fails if an active-low output inverts the off or full endpoint.
    #[test]
    fn active_low_compare_endpoints_are_independent_and_saturated() {
        assert_eq!(
            rgb_led::compares(LedDuty {
                red: 0,
                green: 10000,
                blue: 5000
            }),
            [0, 10000, 5000]
        );
        assert_eq!(
            rgb_led::compares(LedDuty {
                red: u16::MAX,
                green: 1,
                blue: 0
            }),
            [10000, 1, 0]
        );
        assert_eq!(
            rgb_led::compares(LedDuty {
                red: 17,
                green: 83,
                blue: 9210
            }),
            [17, 83, 9210]
        );
    }
}
