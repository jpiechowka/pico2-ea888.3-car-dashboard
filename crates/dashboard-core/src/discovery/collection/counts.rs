//! Distinguish the fixed DID plan from actual command attempts and retained responses.
//!
//! ```
//! use dashboard_core::discovery::collection::Evidence;
//! use dashboard_core::discovery::collection::counts::Counts;
//! let counts = Counts::from(&Evidence::new(0));
//! assert_eq!(counts.attempted, 0, "the plan alone is not a read");
//! ```
use super::{Evidence, ReadStatus, RowRef};
use crate::ble::canyonero::reads::ReadId;
use crate::discovery::capture::{CaptureView, Record};

/// Observed DID counts in the fixed manifest. Adapter commands and CTS are excluded.
///
/// ```
/// use dashboard_core::discovery::collection::Evidence;
/// use dashboard_core::discovery::collection::counts::Counts;
/// let counts = Counts::from(&Evidence::new(0));
/// assert_eq!((counts.replies, counts.positive), (0, 0), "no responses");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Reads with an attempt timestamp, including uncertain submissions, from zero to 28.
    pub attempted: u8,
    /// Fully retained replies including negatives and nondefault session results, at most 28.
    pub replies: u8,
    /// Fully retained positive results, excluding session mismatches, at most 28.
    pub positive: u8,
}

impl Counts {
    /// Accumulates one distinct manifest `row`. A header without its full raw body is incomplete.
    fn record(
        &mut self,
        row: RowRef<'_>,
    ) {
        if row.attempted_at_ms().is_some() {
            self.attempted = self.attempted.strict_add(1);
        }
        if row.complete() {
            self.replies = self.replies.strict_add(1);
            if row.status() == Some(ReadStatus::Positive) {
                self.positive = self.positive.strict_add(1);
            }
        }
    }
}

impl From<&Evidence> for Counts {
    /// Returns counts over the unique live rows in `evidence` without modifying them.
    #[inline]
    fn from(evidence: &Evidence) -> Self {
        let mut counts = Self::default();
        for id in ReadId::ALL {
            counts.record(evidence.row(id));
        }
        counts
    }
}

impl From<&CaptureView<'_>> for Counts {
    /// Returns counts for the decoded manifest in `view`, all zero for captures without collection rows.
    #[inline]
    fn from(view: &CaptureView<'_>) -> Self {
        let mut counts = Self::default();
        for record in view.records() {
            if let Record::Collection(row) = record {
                counts.record(row);
            }
        }
        counts
    }
}
