//! Pure PL022 prescaler selection shared by SPI construction and reconfiguration.

/// Returns (even CPSDVSR, SCR) for requested `freq` Hz and peripheral clock `clk_peri` Hz.
///
/// Requests above the hardware maximum select half the peripheral clock.
/// The selected rational frequency never exceeds the request.
///
/// # Panics
/// A zero clock, zero target or requested frequency below the slowest divider is invalid.
pub(crate) fn calc_prescs(
    clk_peri: u32,
    freq: u32,
) -> (u8, u8) {
    assert!(clk_peri != 0, "SPI peripheral clock must be nonzero");
    assert!(freq != 0, "SPI frequency must be nonzero");
    // Widen before doubling/roundup: all accepted u32 rates must preserve the clock ratio.
    let ratio = u64::from(clk_peri).div_ceil(u64::from(freq) * 2);
    assert!(ratio <= 127 * 256, "Requested too low SPI frequency");
    let presc = ratio.div_ceil(256);
    let postdiv = if presc == 1 { ratio } else { ratio.div_ceil(presc) };
    // The admitted ratio is 1..=32512. The two ceilings give presc in
    // 1..=127 and postdiv in 1..=256, so each register is exactly one byte.
    let cpsdvsr = presc.strict_mul(2);
    let scr = postdiv.strict_sub(1);
    (cpsdvsr.to_le_bytes()[0], scr.to_le_bytes()[0])
}

#[cfg(test)]
/// Regression cases for wide inputs and established valid divider selection.
mod tests {
    // The parent HAL is no_std. Only this test module links the host panic runtime.
    extern crate std as test_std;
    use self::test_std::panic::catch_unwind;
    use super::calc_prescs;

    /// Extreme requested rates must select the fastest legal divider without intermediate overflow.
    ///
    /// # Panics
    /// A high requested rate must produce the fastest legal divider.
    #[test]
    fn high_requested_rates_are_clamped_without_overflow() {
        for rate in [u32::MAX >> 1_u32, 1_u32 << 31_u32, u32::MAX] {
            assert_eq!(calc_prescs(150_000_000, rate), (2, 0));
        }
        assert_eq!(calc_prescs(u32::MAX, u32::MAX), (2, 0));
    }

    /// Valid rates preserve the existing two-stage rounding, including the slowest accepted case.
    ///
    /// # Panics
    /// A divider differed from the reference or exceeded the requested rate.
    #[test]
    fn existing_valid_dividers_are_preserved() {
        for (clock, requested, expected) in [
            (150_000_000, 75_000_000, (2, 0)),
            (150_000_000, 30_000_000, (2, 2)),
            (150_000_000, 100_000, (6, 249)),
            (150_000_000, 2307, (254, 255)),
            (280_000_000, 70_000_000, (2, 1)),
            (150_000_001, 75_000_000, (2, 1)),
        ] {
            let result = calc_prescs(clock, requested);
            assert_eq!(result, expected);
            assert!(u64::from(clock) <= u64::from(requested) * u64::from(result.0) * (u64::from(result.1) + 1));
        }
    }

    /// Unusable inputs must panic instead of yielding an illegal zero prescaler.
    ///
    /// # Panics
    /// Every unusable clock or rate must be rejected before register programming.
    #[test]
    fn zero_and_below_minimum_rates_are_rejected() {
        for (clock, rate) in [(0, 1), (150_000_000, 0), (150_000_000, 2306)] {
            assert!(
                catch_unwind(|| calc_prescs(clock, rate)).is_err(),
                "clock {clock}, rate {rate}"
            );
        }
    }
}
