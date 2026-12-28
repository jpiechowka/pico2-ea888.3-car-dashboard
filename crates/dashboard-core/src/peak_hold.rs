//! Canonical per-widget timed extrema, updated before latest-value coalescing.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{PeakSelection, default_config, validate};
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::alarms::RuleIndex;
//! use dashboard_core::peak_hold::PeakSnapshot;
//! let mut draft = default_config();
//! if let Some(first) = draft.widgets.first_mut() {
//!     first.advanced.peak_mode = PeakSelection::Maximum;
//!     first.advanced.peak_hold_ms = 200;
//! }
//! let observed = validate(draft).map(|config| {
//!     let mut owner = AcquisitionOwner::demo_configured(&config);
//!     assert!(owner.ingest_batch([0.0; 8], 0), "capture zero");
//!     let peaks: PeakSnapshot = *owner.snapshot().peaks();
//!     owner.tick(200);
//!     let current = owner.snapshot();
//!     (
//!         RuleIndex::new(0).and_then(|rule| peaks.value(rule)),
//!         current.peaks().valid_mask(),
//!     )
//! });
//! assert_eq!(
//!     observed,
//!     Ok((Some(0.0), 0)),
//!     "expiry leaves the prior copy intact"
//! );
//! ```
use dashboard_config::{MAX_WIDGETS, PeakSelection, ValidatedConfig};

use crate::alarms::RuleIndex;
use crate::samples::SensorId;

/// Copyable per-widget held extrema in each widget channel's canonical units.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::peak_hold::PeakSnapshot;
/// let initial = AcquisitionOwner::new().snapshot();
/// assert_eq!(*initial.peaks(), PeakSnapshot::EMPTY, "no retained maxima");
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakSnapshot {
    /// Raw held values; only entries with a set validity bit may be presented.
    values: [f32; MAX_WIDGETS],
    /// Validity bits indexed by configured widget/rule index.
    valid: u64,
}
impl PeakSnapshot {
    /// No held values; zero backing storage is not measurement evidence.
    pub const EMPTY: Self = Self {
        values: [0.0; MAX_WIDGETS],
        valid: 0,
    };

    /// Returns the held canonical value for widget `index`, or `None` if absent.
    /// Freshness is enforced by acquisition before publication and by snapshot readers.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::RuleIndex;
    /// use dashboard_core::peak_hold::PeakSnapshot;
    /// let last = RuleIndex::new(63).map(|rule| PeakSnapshot::EMPTY.value(rule));
    /// assert_eq!(last, Some(None), "last slot exists but has no observation");
    /// ```
    #[inline]
    #[must_use = "distinguish a missing peak from a real zero"]
    pub fn value(
        &self,
        index: RuleIndex,
    ) -> Option<f32> {
        let slot = index.index();
        self.values
            .get(slot)
            .copied()
            .filter(|_| self.valid & (1_u64 << slot) != 0)
    }

    /// Returns the widget-indexed presence mask, independent of numeric values.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::peak_hold::PeakSnapshot;
    /// assert_eq!(
    ///     PeakSnapshot::EMPTY.valid_mask(),
    ///     0,
    ///     "backing zeros are absent"
    /// );
    /// ```
    #[inline]
    #[must_use = "only present bits permit reading stored extrema"]
    pub const fn valid_mask(&self) -> u64 { self.valid }
}
/// Acquisition-owned timed extrema before snapshot coalescing; no rendering clock.
pub(crate) struct PeakHolds {
    /// Exclusive expiry timestamps in monotonic milliseconds, meaningful for valid bits.
    until_ms: [u64; MAX_WIDGETS],
    /// Current published values/presence, sharing widget indices with configuration.
    snapshot: PeakSnapshot,
}
impl PeakHolds {
    /// Empty holds with no valid deadlines or measurements.
    pub(super) const EMPTY: Self = Self {
        until_ms: [0; MAX_WIDGETS],
        snapshot: PeakSnapshot::EMPTY,
    };

    /// Returns a copy of current held values without advancing expiry.
    ///
    /// The retained zero at 199 ms stays visible in the old copy after expiry.
    /// See [`exclusive_hold_deadline_and_equal_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/peak_hold.rs).
    pub(super) const fn snapshot(&self) -> PeakSnapshot { self.snapshot }

    /// Invalidates all holds; old values/deadlines remain inaccessible behind the mask.
    ///
    /// A statistics reset at generation one drops the held boost peak.
    /// See [`exclusive_hold_deadline_and_equal_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/peak_hold.rs).
    pub(super) const fn clear(&mut self) { self.snapshot.valid = 0; }

    /// Invalidates all widgets in immutable `config` that use canonical `channel`.
    ///
    /// A boost transport fault at 202 ms makes the previous extremum unavailable.
    /// See [`exclusive_hold_deadline_and_equal_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/peak_hold.rs).
    pub(super) fn clear_channel(
        &mut self,
        config: &ValidatedConfig,
        channel: SensorId,
    ) {
        for (slot, widget) in config.config().widgets.iter().enumerate() {
            if widget.channel.scalar() == Some(channel.channel()) {
                self.snapshot.valid &= !(1_u64 << slot);
            }
        }
    }

    /// Applies fresh canonical `value` for `channel` at monotonic `at` milliseconds
    /// to matching enabled widgets in `config`. Replaces missing/expired holds or
    /// strictly better extrema and restarts their saturating deadline; equality
    /// does not extend a live hold. Caller validates value/time/source and binds
    /// the same configuration for the entire owner's lifetime.
    ///
    /// A matching boost value at 100 ms leaves the first 200 ms deadline intact.
    /// See [`exclusive_hold_deadline_and_equal_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/peak_hold.rs).
    pub(super) fn sample(
        &mut self,
        config: &ValidatedConfig,
        channel: SensorId,
        value: f32,
        at: u64,
    ) {
        let entries = self.snapshot.values.iter_mut().zip(&mut self.until_ms);
        for (slot, (widget, (held, deadline))) in config.config().widgets.iter().zip(entries).enumerate() {
            if widget.channel.scalar() != Some(channel.channel()) {
                continue;
            }
            let bit = 1_u64 << slot;
            let better = match widget.advanced.peak_mode {
                PeakSelection::Maximum => value > *held,
                PeakSelection::Minimum => value < *held,
                PeakSelection::Off => continue,
            };
            if self.snapshot.valid & bit == 0 || at >= *deadline || better {
                *held = value;
                *deadline = at.saturating_add(u64::from(widget.advanced.peak_hold_ms));
                self.snapshot.valid |= bit;
            }
        }
    }

    /// Clears holds at/after their deadline at monotonic `now` milliseconds or
    /// when their channel's `fresh` entry is false, using immutable `config`.
    /// Returns whether validity changed; does not fabricate a replacement peak.
    ///
    /// A deadline saturated to the last millisecond expires exactly at that clock value.
    /// See [`exclusive_hold_deadline_and_equal_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/peak_hold.rs).
    pub(super) fn expire(
        &mut self,
        config: &ValidatedConfig,
        fresh: [bool; 8],
        now: u64,
    ) -> bool {
        let before = self.snapshot.valid;
        for (slot, (widget, &deadline)) in config.config().widgets.iter().zip(&self.until_ms).enumerate() {
            if now >= deadline
                || widget
                    .channel
                    .scalar()
                    .is_none_or(|channel| !SensorId::from_channel(channel).lane(&fresh))
            {
                self.snapshot.valid &= !(1_u64 << slot);
            }
        }
        before != self.snapshot.valid
    }
}
/// Every admitted widget owns one distinct bit in the publication.
const _: () = assert!(MAX_WIDGETS <= 64, "peak mask cannot represent every widget");
/// Fixed acquisition-side memory budget for 64 widget values and deadlines.
const _: () = assert!(size_of::<PeakHolds>() == 776, "peak owner size changed");
/// Fixed publication size prevents per-widget hold state from growing silently.
const _: () = assert!(size_of::<PeakSnapshot>() == 264, "peak publication size changed");

#[cfg(test)]
/// Exercise ties, exact expiry, independent slots and saturated deadlines.
mod tests {
    extern crate alloc;
    use dashboard_config::{default_config, validate};

    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::acquisition::AcquisitionOwner;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    use crate::samples::Quality;

    /// A tie does not restart the deadline. The live value survives expiry.
    ///
    /// # Errors
    /// Return missing configuration, rejected samples or an incorrect peak observation.
    #[test]
    fn exclusive_hold_deadline_and_equal_sample() -> Result<(), String> {
        let mut draft = default_config();
        let tile = draft.widgets.first_mut().checked()?;
        check_eq!(tile.channel.scalar(), Some(SensorId::Boost.channel()));
        tile.advanced.peak_mode = PeakSelection::Maximum;
        tile.advanced.peak_hold_ms = 200;
        let config = validate(draft).checked()?;
        let mut owner = AcquisitionOwner::demo_configured(&config);
        let rule = RuleIndex::new(0).checked()?;
        for at in [0, 100] {
            check!(owner.ingest_batch([0.0; 8], at));
        }
        owner.tick(199);
        let held = owner.snapshot();
        check_eq!(held.peak_at(rule, 199), Some(0.0));
        owner.tick(200);
        let expired = owner.snapshot();
        check_eq!(expired.peak_at(rule, 200), None);
        check_eq!(expired.value_at(SensorId::Boost, 200), Some(0.0));
        check_eq!(held.sequence(), expired.sequence());
        check!(owner.ingest_batch([-1.0; 8], 201));
        check_eq!(owner.snapshot().peak_at(rule, 201), Some(-1.0));
        check!(owner.mark_fault(SensorId::Boost, Quality::TransportError, 202));
        check_eq!(owner.snapshot().peaks().valid_mask(), 0);
        check!(owner.ingest_batch([0.5; 8], 203));
        check!(owner.reset_statistics(1));
        check_eq!(owner.snapshot().peak_at(rule, 203), None);
        check!(owner.ingest_batch([1.0; 8], u64::MAX - 100));
        owner.tick(u64::MAX - 1);
        check_eq!(owner.snapshot().peak_at(rule, u64::MAX - 1), Some(1.0));
        owner.tick(u64::MAX);
        check_eq!(owner.snapshot().peak_at(rule, u64::MAX), None);
        Ok(())
    }
}
