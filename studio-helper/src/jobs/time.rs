//! Checked wall-clock conversion and nondecreasing job elapsed-time observations.
//!
//! # Examples
//!
//! ```rust
//! use studio_helper::jobs::time::monotonic_elapsed;
//! let mut anomaly = false;
//! let elapsed = monotonic_elapsed(40, None, &mut anomaly);
//! assert_eq!(elapsed, 40, "retain last observation");
//! assert!(anomaly, "clock unavailable");
//! ```
use std::time::{SystemTime, UNIX_EPOCH};
/// Returns `value` milliseconds as `u64`, or `None` when it cannot fit exactly.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::time::checked_millis;
/// assert_eq!(checked_millis(0), Some(0), "available zero");
/// assert_eq!(checked_millis(u128::MAX), None, "no truncation");
/// ```
#[must_use = "distinguish overflow from a zero duration"]
#[inline]
pub fn checked_millis(value: u128) -> Option<u64> { u64::try_from(value).ok() }
/// Returns `current` elapsed milliseconds if available and at least `previous`.
/// Otherwise retain `previous` and latch `anomaly`; valid observations never clear it.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::time::monotonic_elapsed;
/// let mut anomaly = false;
/// assert_eq!(
///     monotonic_elapsed(4, Some(3), &mut anomaly),
///     4,
///     "reject backwards observation"
/// );
/// assert_eq!(
///     monotonic_elapsed(4, Some(5), &mut anomaly),
///     5,
///     "resume progress"
/// );
/// assert!(anomaly, "sticky anomaly");
/// ```
#[inline]
pub const fn monotonic_elapsed(
    previous: u64,
    current: Option<u64>,
    anomaly: &mut bool,
) -> u64 {
    match current {
        Some(value) if value >= previous => value,
        _ => {
            *anomaly = true;
            previous
        }
    }
}
/// Returns whole UTC milliseconds since Unix epoch for `time`; `None` means a
/// pre-epoch observation or an elapsed value exceeding `u64`, never a fabricated zero.
///
/// # Examples
///
/// ```rust
/// use core::time::Duration;
/// use std::time::UNIX_EPOCH;
///
/// use studio_helper::jobs::time::utc_millis;
/// assert_eq!(utc_millis(UNIX_EPOCH), Some(0), "exact epoch");
/// let before = UNIX_EPOCH.checked_sub(Duration::from_secs(1));
/// assert!(
///     before.is_some_and(|time| utc_millis(time).is_none()),
///     "pre-epoch"
/// );
/// ```
#[must_use = "preserve unavailable wall-clock observations"]
#[inline]
pub fn utc_millis(time: SystemTime) -> Option<u64> { checked_millis(time.duration_since(UNIX_EPOCH).ok()?.as_millis()) }
