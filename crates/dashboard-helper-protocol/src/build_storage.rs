//! Bounded local storage summaries; they never confer artifact/flash authority.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_helper_protocol::{BoundedVec, BuildStorage, Text, Wire as _};
//! let check = Text::new("no builds").and_then(|reason| {
//!     BuildStorage {
//!         attempts: BoundedVec::default(),
//!         reason,
//!     }
//!     .validate()
//! });
//! assert_eq!(check, Ok(()), "no retained attempts");
//! ```
use serde::{Deserialize, Serialize};

use crate::{AttemptId, BoundedVec, Error, Text, Wire, serialized_bound};
/// Observed attempt-directory category; none of these states grants flash authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::BuildAttemptState;
///
/// let json = serde_json::to_string(&BuildAttemptState::Incomplete);
/// assert!(matches!(json, Ok(text) if text == r#""incomplete""#), "wire spelling for Incomplete");
/// ```
pub enum BuildAttemptState {
    /// An artifact record was recognized in the attempt directory.
    Artifact,
    /// A failed-attempt marker was recognized.
    Failed,
    /// Active/incomplete reservation marker; cleanup and new-build admission preserve it for review.
    Incomplete,
}
/// Bounded storage accounting for one local build attempt.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{
///     AttemptId,
///     BuildAttemptState,
///     BuildAttemptSummary,
///     Error,
///     Wire as _,
/// };
/// let check = AttemptId::new("a".repeat(32)).and_then(|attempt_id| {
///     BuildAttemptSummary {
///         attempt_id,
///         state: BuildAttemptState::Failed,
///         bytes: u64::MAX,
///         protected: false,
///     }
///     .validate()
/// });
/// assert_eq!(
///     check,
///     Err(Error::Bounds),
///     "the storage report is capped at sixteen GiB per attempt"
/// );
/// ```
pub struct BuildAttemptSummary {
    /// Attempt directory identity admitted by the helper's storage traversal.
    pub attempt_id: AttemptId,
    /// Observed durable record category; not a live job status.
    pub state: BuildAttemptState,
    /// Recorded accounted/reserved bytes, at most 16 GiB; not current free disk space or a live rescan.
    pub bytes: u64,
    /// Cleanup must preserve this attempt because an owner protects it or the reservation is incomplete.
    pub protected: bool,
}
impl Wire for BuildAttemptSummary {
    /// Per-attempt JSON cap in bytes.
    const MAX_BYTES: usize = 1024;

    /// Return success within the 16 GiB accounting bound; return `Bounds` above it.
    #[inline]
    /// A protected failed attempt fits at exactly sixteen GiB in
    /// [`retained_records_do_not_imply_readiness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn validate(&self) -> Result<(), Error> {
        if self.bytes > 16 * 1024 * 1024 * 1024 {
            Err(Error::Bounds)
        } else {
            Ok(())
        }
    }
}
/// Storage directory report; `reason` communicates bounded traversal/cleanup availability.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{BoundedVec, BuildStorage, Text, Wire as _};
/// let check = Text::new("no builds").and_then(|reason| {
///     BuildStorage {
///         attempts: BoundedVec::default(),
///         reason,
///     }
///     .validate()
/// });
/// assert_eq!(check, Ok(()), "no retained attempts");
/// ```
pub struct BuildStorage {
    /// At most twenty-one attempt summaries; no live artifact authority is implied.
    pub attempts: BoundedVec<BuildAttemptSummary, 21>,
    /// Bounded storage policy or availability explanation; empty text is permitted by the wire type.
    pub reason: Text<512>,
}
impl Wire for BuildStorage {
    /// Complete storage-report JSON cap in bytes.
    const MAX_BYTES: usize = 0x8000;

    /// Return success when every attempt is bounded and the serialized envelope fits.
    #[inline]
    /// A protected failed attempt fits at exactly sixteen GiB in
    /// [`retained_records_do_not_imply_readiness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn validate(&self) -> Result<(), Error> {
        for attempt in self.attempts.iter() {
            attempt.validate()?;
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
