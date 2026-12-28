//! Small hardware-independent contracts used by the radio owner.

use crate::view_config::BleProfile;

/// Discovered GATT write procedure selected before a protocol transaction starts.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::runtime::{WriteMode, write_mode};
/// use dashboard_core::view_config::BleProfile;
/// let mode = write_mode(BleProfile::VlinkerMcPlus, true, false, true);
/// assert_eq!(mode, Some(WriteMode::Command), "MC+ command-only endpoint");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    /// Acknowledged ATT Write Request; preferred whenever supported.
    Request,
    /// ATT Write Command without response; permitted only for the MC+ profile.
    Command,
}

/// Decide from discovered properties. Never switch write type after a failure.
///
/// CX and the fixture require acknowledged writes. MC+ also supports the
/// command-only characteristic used by its published embedded integration.
///
/// Returns the mode for `profile` when `notify` is supported: prefer acknowledged
/// `response`, otherwise allow `command` only for MC+. Missing notification/write
/// capability returns `None`; flags are discovered properties, not retry suggestions.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::runtime::{WriteMode, write_mode};
/// use dashboard_core::view_config::BleProfile;
/// let profile = BleProfile::ObdLinkCx;
/// assert_eq!(
///     write_mode(profile, true, true, true),
///     Some(WriteMode::Request),
///     "acknowledged"
/// );
/// assert_eq!(
///     write_mode(profile, true, false, true),
///     None,
///     "no command fallback"
/// );
/// ```
#[must_use = "Respect the profile and notification requirements before writing."]
#[inline]
pub const fn write_mode(
    profile: BleProfile,
    notify: bool,
    response: bool,
    command: bool,
) -> Option<WriteMode> {
    if !notify {
        None
    } else if response {
        Some(WriteMode::Request)
    } else if matches!(profile, BleProfile::VlinkerMcPlus) && command {
        Some(WriteMode::Command)
    } else {
        None
    }
}

/// Conservative mitigation for observed CYW43 receive corruption; not a proven
/// hardware fix. Both radio owners use this ceiling, independently of LCD SPI.
/// See docs/hardware/cyw43-transport-follow-up.md.
pub const RADIO_GSPI_MAX_HZ: u32 = 2_500_000;

/// Locked cyw43-pio uses two PIO cycles per clock. Integer dividers avoid
/// fractional short cycles and select its low-speed program at supported clocks.
///
/// Returns the minimum integer divider keeping radio clock at/below the ceiling for
/// `cpu_hz` in 1..=300000000 Hz, or `None` outside that range. This is configured timing.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::runtime::pio_divider;
/// assert_eq!(pio_divider(150_000_000), Some(30), "stock divider");
/// assert_eq!(pio_divider(300_000_001), None, "unsupported frequency");
/// ```
#[must_use = "Configure the PIO program only for a supported source clock."]
#[inline]
pub const fn pio_divider(cpu_hz: u32) -> Option<u16> {
    if cpu_hz == 0 || cpu_hz > 300_000_000 {
        return None;
    }
    let Ok(divider) = u16::try_from(cpu_hz.div_ceil(2 * RADIO_GSPI_MAX_HZ)) else {
        return None;
    };
    Some(divider)
}

/// Configured GSPI frequency, rounded down to Hz; not a physical measurement.
///
/// Returns `cpu_hz / (2 * divider)` using [`pio_divider`], or `None` for an unsupported
/// CPU rate. Sub-two-hertz synthetic inputs can round to zero; hardware clocks are much higher.
/// `cpu_hz` is the actual configured PIO source frequency in hertz.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::runtime::radio_bus_hz;
/// assert_eq!(
///     radio_bus_hz(280_000_000),
///     Some(2_500_000),
///     "two cycles per clock"
/// );
/// assert_eq!(radio_bus_hz(0), None, "unknown source");
/// ```
#[must_use = "Report the configured rate without guessing unsupported clocks."]
#[inline]
pub const fn radio_bus_hz(cpu_hz: u32) -> Option<u32> {
    match pio_divider(cpu_hz) {
        Some(divider) => cpu_hz.checked_div(u32::from(divider).strict_mul(2)),
        None => None,
    }
}

/// Observe completed radio bus boundaries, never a timer-only heartbeat.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::runtime::Liveness;
/// let mut live = Liveness::new(0);
/// assert!(live.observe(1, 20, false), "progress");
/// assert!(!live.observe(1, 520, false), "500 ms stall");
/// ```
#[derive(Debug)]
pub struct Liveness {
    /// Last observed completed radio-boundary counter; wrapping is detected by inequality.
    previous: u32,
    /// Boot-relative milliseconds of the latest boundary change or maintenance rebase.
    last_ms: u64,
    /// Latest observer call time in milliseconds, guarding time reversal even during maintenance.
    observed_ms: u64,
    /// At least one changed boundary count has been seen, selecting the shorter deadline.
    started: bool,
    /// Terminal failure latch; later boundaries or maintenance never restore liveness.
    failed: bool,
}
impl Liveness {
    /// Returns a monitor initialized at boot-relative `now_ms`, allowing 10000 ms for
    /// the first changed boundary count and 500 ms between subsequent changes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::runtime::Liveness;
    /// let mut live = Liveness::new(0);
    /// assert!(live.observe(0, 9_999, false), "boot grace");
    /// assert!(!live.observe(0, 10_000, false), "startup deadline");
    /// ```
    #[must_use = "Retain liveness history across observations."]
    #[inline]
    pub const fn new(now_ms: u64) -> Self {
        Self {
            previous: 0,
            last_ms: now_ms,
            observed_ms: now_ms,
            started: false,
            failed: false,
        }
    }

    /// Updates `self` with completed-boundary `count` at boot-relative `now_ms` milliseconds.
    /// `maintenance` rebases the boundary deadline while a separate monitor bounds the pause.
    /// Returns true while live; deadline equality, reversed time or an earlier failure
    /// returns false and latches failure. Any count change (including wrap) is progress;
    /// caller must sample often enough not to miss an entire counter wrap.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::runtime::Liveness;
    /// let mut live = Liveness::new(0);
    /// assert!(live.observe(1, 2, false), "first boundary");
    /// assert!(!live.observe(2, 1, true), "clock reversal");
    /// assert!(!live.observe(3, 3, false), "failure stays latched");
    /// ```
    #[must_use = "Withhold watchdog progress when radio liveness fails."]
    #[inline]
    pub const fn observe(
        &mut self,
        count: u32,
        now_ms: u64,
        maintenance: bool,
    ) -> bool {
        if self.failed || now_ms < self.observed_ms {
            self.failed = true;
            return false;
        }
        self.observed_ms = now_ms;
        if count != self.previous {
            self.started = true;
            self.previous = count;
            self.last_ms = now_ms;
        }
        // The existing maintenance monitor independently bounds the whole pause
        // and withholds watchdog feeds; this only rebases radio liveness.
        if maintenance {
            self.last_ms = now_ms;
        }
        let budget = if self.started { 500 } else { 10_000 };
        self.failed = now_ms.saturating_sub(self.last_ms) >= budget;
        !self.failed
    }
}

/// A radio deadline and its last observation belong to one monitor.
impl !Copy for Liveness {}

#[cfg(test)]
/// Profile/write, integer-clock and latched-liveness regressions.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Returns unit after checking notification necessity, acknowledged-write preference
    /// and MC+-only command fallback.
    ///
    /// # Errors
    /// Returns an error for a missing notification or an incompatible write mode accepted by policy.
    #[test]
    fn gatt_modes_require_notify_and_profile_compatible_writes() -> Result<(), Message> {
        use crate::view_config::BleProfile::{ObdLinkCx, TestPeer, VlinkerMcPlus};
        for profile in [ObdLinkCx, TestPeer, VlinkerMcPlus] {
            for response in [false, true] {
                for command in [false, true] {
                    check_eq!(write_mode(profile, false, response, command), None);
                }
            }
            check_eq!(write_mode(profile, true, false, false), None);
        }
        // MC+ source uses Write Command; prefer an acknowledged write if exposed.
        check_eq!(write_mode(VlinkerMcPlus, true, false, true), Some(WriteMode::Command));
        check_eq!(write_mode(VlinkerMcPlus, true, true, true), Some(WriteMode::Request));
        for profile in [ObdLinkCx, TestPeer] {
            check_eq!(write_mode(profile, true, false, true), None);
            check_eq!(write_mode(profile, true, true, false), Some(WriteMode::Request));
        }

        Ok(())
    }

    /// Returns unit after checking stock/expert dividers and rounding boundaries.
    ///
    /// # Errors
    /// Returns an error for a missing, too fast or nonminimal integer divider.
    #[test]
    fn conservative_bus_clock_uses_the_same_ceiling_at_stock_and_expert() -> Result<(), Message> {
        check_eq!(pio_divider(150_000_000), Some(30));
        check_eq!(pio_divider(280_000_000), Some(56));
        for hz in [1, 4_999_999, 5_000_000, 5_000_001, 299_999_999, 300_000_000] {
            let divider = u64::from(pio_divider(hz).checked()?);
            check!(u64::from(hz) <= divider * 2 * 2_500_000);
            check!(divider == 1 || u64::from(hz) > (divider - 1) * 2 * 2_500_000);
        }

        Ok(())
    }

    /// Returns unit after checking all supported CPU profiles and invalid endpoints.
    ///
    /// # Errors
    /// Returns an error for an invalid clock admitted or an incorrect supported divider.
    #[test]
    fn integer_radio_clock_is_bounded_at_all_supported_cpu_speeds() -> Result<(), Message> {
        for hz in [
            132_000_000,
            140_000_000,
            150_000_000,
            250_000_000,
            280_000_000,
            290_400_000,
            300_000_000,
        ] {
            let divider = u32::from(pio_divider(hz).checked()?);
            check!(hz <= divider * 2 * RADIO_GSPI_MAX_HZ);
            check!(divider == 1 || hz > (divider - 1) * 2 * RADIO_GSPI_MAX_HZ);
        }
        check_eq!(pio_divider(0), None);
        check_eq!(pio_divider(300_000_001), None);
        check_eq!(pio_divider(u32::MAX), None);

        Ok(())
    }

    /// Returns unit after checking startup/exact 500 ms deadlines, terminal latching and
    /// boundary-counter wrap.
    ///
    /// # Errors
    /// Returns an error if boot or stall expiry permits late recovery.
    #[test]
    fn initialization_and_stalled_boundary_deadlines_latch() -> Result<(), Message> {
        let mut live = Liveness::new(20);
        check!(live.observe(0, 10_019, false));
        check!(!live.observe(0, 10_020, false));
        check!(!live.observe(1, 10_021, false));
        let mut running = Liveness::new(0);
        check!(running.observe(u32::MAX, 100, false));
        check!(running.observe(0, 101, false));
        check!(running.observe(0, 600, false));
        check!(!running.observe(0, 601, false));

        Ok(())
    }

    /// Returns unit after checking maintenance rebasing and a backward clock during
    /// maintenance.
    ///
    /// # Errors
    /// Returns an error if maintenance masks a reversed timestamp or consumes the stall budget.
    #[test]
    fn maintenance_rebases_without_masking_clock_reversal() -> Result<(), Message> {
        let mut live = Liveness::new(0);
        check!(live.observe(1, 1, false));
        check!(live.observe(1, 400, true));
        check!(live.observe(1, 800, true));
        check!(live.observe(2, 801, false));
        check!(!live.observe(3, 800, true));

        Ok(())
    }
}
