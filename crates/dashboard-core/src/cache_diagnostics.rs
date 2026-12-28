//! Bounded render-cache exhaustion metadata. Application owners choose where to report it.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::cache_diagnostics::{
//!     CacheExhaustionCause,
//!     CacheExhaustionSeen,
//!     CacheExhaustionStatus,
//! };
//! let mut reporter = CacheExhaustionSeen::new();
//! let status = CacheExhaustionStatus::from_cause(CacheExhaustionCause::ConfigIssuer);
//! assert_eq!(
//!     reporter.observe(status).causes().count(),
//!     1,
//!     "first observation"
//! );
//! assert_eq!(
//!     reporter.observe(status),
//!     CacheExhaustionStatus::EMPTY,
//!     "already reported"
//! );
//! ```
use core::fmt;

use dashboard_config::{CacheIdentityStatus, Channel};

/// Bounded identity domain that exhausted; reporting never restores/reuses IDs.
///
/// # Examples
///
/// ```
/// use dashboard_config::Channel;
/// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
/// let oil = CacheExhaustionCause::GraphRevision(Channel::Oil);
/// let status = CacheExhaustionStatus::from_cause(oil);
/// assert_eq!(
///     status.causes().next(),
///     Some(oil),
///     "retain the exhausted channel"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheExhaustionCause {
    /// Validated-configuration origin issuer cannot mint another proof.
    ConfigIssuer,
    /// Acquisition run-origin issuer cannot mint another proof.
    AcquisitionIssuer,
    /// One channel's graph-content revision overflowed.
    GraphRevision(
        /// Canonical channel whose graph must be conservatively redrawn.
        Channel,
    ),
    /// Warning episode identity exhausted; acknowledgments cannot be safely matched.
    WarningEventSerial,
    /// Warning-command request identity exhausted.
    WarningRequestId,
}

/// Two-byte set of exhaustion causes, suitable for coherent snapshot publication.
///
/// # Examples
///
/// ```
/// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
/// let cause = CacheExhaustionCause::WarningRequestId;
/// let status = CacheExhaustionStatus::from_cause(cause);
/// assert!(
///     status.union(status).causes().eq([cause]),
///     "a repeated cause occupies one bit"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheExhaustionStatus(
    /// Bits 0/1 issuer, 2..9 graph channels, 10/11 warning domains.
    u16,
);

impl CacheExhaustionStatus {
    /// No observed exhaustion; absence of data is not itself an exhaustion report.
    pub const EMPTY: Self = Self(0);

    /// Returns a set containing exactly `cause` in the stable domain-bit mapping.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
    /// let event = CacheExhaustionCause::WarningEventSerial;
    /// assert!(
    ///     CacheExhaustionStatus::from_cause(event)
    ///         .causes()
    ///         .eq([event]),
    ///     "warning episode exhaustion"
    /// );
    /// ```
    #[inline]
    #[must_use = "Retain the cause for reporting."]
    pub const fn from_cause(cause: CacheExhaustionCause) -> Self {
        Self(
            1 << match cause {
                CacheExhaustionCause::ConfigIssuer => 0,
                CacheExhaustionCause::AcquisitionIssuer => 1,
                CacheExhaustionCause::GraphRevision(channel) => channel.index().strict_add(2),
                CacheExhaustionCause::WarningEventSerial => 10,
                CacheExhaustionCause::WarningRequestId => 11,
            },
        )
    }

    /// Returns configuration-issuer exhaustion only for exhausted `status`;
    /// other identity states produce an empty set.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::CacheIdentityStatus;
    /// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
    /// assert_eq!(
    ///     CacheExhaustionStatus::from_config(CacheIdentityStatus::Untracked),
    ///     CacheExhaustionStatus::EMPTY,
    ///     "no proof is not exhaustion"
    /// );
    /// assert!(
    ///     CacheExhaustionStatus::from_config(CacheIdentityStatus::Exhausted)
    ///         .causes()
    ///         .eq([CacheExhaustionCause::ConfigIssuer]),
    ///     "configuration issuer exhausted"
    /// );
    /// ```
    #[inline]
    #[must_use = "An exhausted configuration issuer requires conservative redraw."]
    pub const fn from_config(status: CacheIdentityStatus) -> Self {
        match status {
            CacheIdentityStatus::Exhausted => Self::from_cause(CacheExhaustionCause::ConfigIssuer),
            CacheIdentityStatus::Tracked | CacheIdentityStatus::Untracked => Self::EMPTY,
        }
    }

    /// Returns the union with `other`, retaining every cause from either set.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
    /// let config = CacheExhaustionStatus::from_cause(CacheExhaustionCause::ConfigIssuer);
    /// let origin = CacheExhaustionStatus::from_cause(CacheExhaustionCause::AcquisitionIssuer);
    /// assert_eq!(
    ///     config.union(origin).causes().count(),
    ///     2,
    ///     "independent issuer failures"
    /// );
    /// ```
    #[inline]
    #[must_use = "The original sets remain unchanged."]
    pub const fn union(
        self,
        other: Self,
    ) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns each cause once in issuer, channel-index, then warning-domain order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
    /// let late = CacheExhaustionCause::WarningRequestId;
    /// let early = CacheExhaustionCause::AcquisitionIssuer;
    /// let status =
    ///     CacheExhaustionStatus::from_cause(late).union(CacheExhaustionStatus::from_cause(early));
    /// assert!(
    ///     status.causes().eq([early, late]),
    ///     "issuers precede warnings"
    /// );
    /// ```
    #[inline]
    pub fn causes(self) -> impl Iterator<Item = CacheExhaustionCause> {
        (0_usize..12).filter_map(move |bit| {
            if self.0 & (1_u16 << bit) == 0 {
                return None;
            }
            Some(match bit {
                0 => CacheExhaustionCause::ConfigIssuer,
                1 => CacheExhaustionCause::AcquisitionIssuer,
                10 => CacheExhaustionCause::WarningEventSerial,
                11 => CacheExhaustionCause::WarningRequestId,
                _ => CacheExhaustionCause::GraphRevision(*Channel::ALL.get(bit.strict_sub(2))?),
            })
        })
    }
}

/// Reporter-local deduplication; a dropped report is still seen and is not retried.
///
/// # Examples
///
/// ```
/// use dashboard_core::cache_diagnostics::{
///     CacheExhaustionCause,
///     CacheExhaustionSeen,
///     CacheExhaustionStatus,
/// };
/// let status = CacheExhaustionStatus::from_cause(CacheExhaustionCause::WarningEventSerial);
/// let mut reporter = CacheExhaustionSeen::new();
/// assert_eq!(reporter.observe(status), status, "first reporter");
/// assert_eq!(
///     reporter.observe(status),
///     CacheExhaustionStatus::EMPTY,
///     "same reporter"
/// );
/// assert_eq!(
///     CacheExhaustionSeen::new().observe(status),
///     status,
///     "independent reporter"
/// );
/// ```
#[derive(Default, Debug)]
pub struct CacheExhaustionSeen(
    /// Union of causes already observed by this reporter.
    u16,
);
impl CacheExhaustionSeen {
    /// Returns a reporter with no observed causes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cache_diagnostics::{
    ///     CacheExhaustionCause,
    ///     CacheExhaustionSeen,
    ///     CacheExhaustionStatus,
    /// };
    /// let first = CacheExhaustionStatus::from_cause(CacheExhaustionCause::AcquisitionIssuer);
    /// assert_eq!(
    ///     CacheExhaustionSeen::new().observe(first),
    ///     first,
    ///     "empty history"
    /// );
    /// ```
    #[inline]
    #[must_use = "Keep one reporter across snapshots."]
    pub const fn new() -> Self { Self(0) }

    /// Returns only newly seen causes from `status` and permanently records all
    /// its bits. Reporting success/failure does not affect drawing or this history.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cache_diagnostics::{
    ///     CacheExhaustionCause,
    ///     CacheExhaustionSeen,
    ///     CacheExhaustionStatus,
    /// };
    /// let mut seen = CacheExhaustionSeen::new();
    /// let config = CacheExhaustionStatus::from_cause(CacheExhaustionCause::ConfigIssuer);
    /// let request = CacheExhaustionStatus::from_cause(CacheExhaustionCause::WarningRequestId);
    /// assert_eq!(seen.observe(config), config, "first cause");
    /// assert_eq!(
    ///     seen.observe(config.union(request)),
    ///     request,
    ///     "only new cause"
    /// );
    /// ```
    #[inline]
    pub const fn observe(
        &mut self,
        status: CacheExhaustionStatus,
    ) -> CacheExhaustionStatus {
        let fresh = CacheExhaustionStatus(status.0 & !self.0);
        self.0 |= status.0;
        fresh
    }
}

impl fmt::Display for CacheExhaustionCause {
    /// Writes a human-readable cause to `f`, returning unit without retrying IDs.
    ///
    /// The warning event message fits a 40-byte log in
    /// [`all_causes_survive_the_firmware_message_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/cache_diagnostics.rs).
    ///
    /// # Errors
    ///
    /// Returns the first sink error. The sink may already contain part of the text.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match *self {
            Self::ConfigIssuer => f.write_str("Cache config IDs exhausted"),
            Self::AcquisitionIssuer => f.write_str("Cache origin IDs exhausted"),
            Self::WarningEventSerial => f.write_str("Warning event IDs exhausted, ACK off"),
            Self::WarningRequestId => f.write_str("Warning request IDs exhausted"),
            Self::GraphRevision(channel) => write!(f, "Cache graph {} exhausted", channel.label()),
        }
    }
}

/// Snapshot footprint invariant for cause metadata.
const _: () = assert!(
    size_of::<CacheExhaustionStatus>() == 2,
    "cache status must fit one 16-bit snapshot field"
);
/// Reporter footprint invariant for deduplication state.
const _: () = assert!(
    size_of::<CacheExhaustionSeen>() == 2,
    "reporter history must fit one 16-bit mask"
);

/// A single consumer reports each permanent cache loss only once.
impl !Copy for CacheExhaustionSeen {}

#[cfg(test)]
/// Cache reporting regressions using the same fixed-size message sink as firmware.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{check, check_eq};
    use crate::logging::{Entry, Level};

    /// Keep all twelve causes in catalogue order in the existing firmware log.
    ///
    /// # Errors
    ///
    /// Return the first truncated, reordered or omitted cause.
    #[test]
    fn all_causes_survive_the_firmware_message_limit() -> Result<(), String> {
        let expected = [
            CacheExhaustionCause::ConfigIssuer,
            CacheExhaustionCause::AcquisitionIssuer,
        ]
        .into_iter()
        .chain(Channel::ALL.map(CacheExhaustionCause::GraphRevision))
        .chain([
            CacheExhaustionCause::WarningEventSerial,
            CacheExhaustionCause::WarningRequestId,
        ]);
        let status = expected
            .clone()
            .rev()
            .fold(CacheExhaustionStatus::EMPTY, |previous, cause| {
                previous.union(CacheExhaustionStatus::from_cause(cause))
            });
        check_eq!(status.0, 0x0FFF);
        check!(status.causes().eq(expected));
        for cause in status.causes() {
            let entry = Entry::new(Level::Info, 0, format_args!("{cause}"));
            check!(
                !entry.message.truncated(),
                "{cause:?} retained only {:?}",
                entry.message.as_str()
            );
            check_eq!(entry.message.as_str(), format!("{cause}"));
            if cause == CacheExhaustionCause::WarningEventSerial {
                check_eq!(entry.message.as_str(), "Warning event IDs exhausted, ACK off");
            }
        }
        Ok(())
    }

    /// Verify the twelve stable bits and one-shot delivery separately for every subset.
    ///
    /// # Errors
    ///
    /// Return a wrong bit, order or failure to retain previously delivered causes.
    #[test]
    fn cause_bits_and_seen_history_cover_every_subset() -> Result<(), String> {
        for mask in 0_u16..=0x0FFF {
            let status = CacheExhaustionStatus(mask);
            let mut reporter = CacheExhaustionSeen::new();
            let fresh = reporter.observe(status);
            check_eq!(fresh, status);
            check_eq!(
                reporter.observe(CacheExhaustionStatus::EMPTY),
                CacheExhaustionStatus::EMPTY
            );
            check_eq!(reporter.observe(status), CacheExhaustionStatus::EMPTY);
            check_eq!(reporter.observe(CacheExhaustionStatus(0x0FFF)).0, mask ^ 0x0FFF);
            let mut bits = (0_u32..12).filter(|bit| mask & (1_u16 << bit) != 0);
            for cause in fresh.causes() {
                let single = CacheExhaustionStatus::from_cause(cause);
                check_eq!(single.0.count_ones(), 1);
                check_eq!(Some(single.0.trailing_zeros()), bits.next());
            }
            check_eq!(bits.next(), None);
        }
        Ok(())
    }
}
