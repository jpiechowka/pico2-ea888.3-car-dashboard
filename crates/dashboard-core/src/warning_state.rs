//! Shared command and presentation contracts. Threshold evaluation stays in alarms.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::status_led::PresentedWarning;
//! use dashboard_core::warning_state::{CommandResult, WarningRequests};
//! let mut requests = WarningRequests::new();
//! let page = PresentedWarning {
//!     run_id: 8,
//!     event_serial: 4,
//!     rules: 3,
//! };
//! let issued = requests.request_presented(page);
//! let retired = issued.map(|command| requests.complete(CommandResult::rejected(command)));
//! assert_eq!(
//!     retired,
//!     Ok(true),
//!     "a complete rejection retires one request"
//! );
//! assert_eq!(requests.pending(), None, "no command to retry");
//! ```
use crate::acquisition::DashboardSnapshot;
use crate::alarms::Status;
use crate::status_led::PresentedWarning;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Acknowledgment request bound to one source run and observed warning episode frontier.
///
/// # Examples
///
/// ```
/// use dashboard_core::warning_state::{WarningCommand, WarningRequests};
/// let mut requests = WarningRequests::new();
/// let command = requests.request(4, 20, 3);
/// assert_eq!(
///     command,
///     Ok(WarningCommand {
///         request_id: 1,
///         run_id: 4,
///         observed_event_serial: 20,
///         rules: 3
///     }),
///     "bind to the displayed episode frontier"
/// );
/// ```
pub struct WarningCommand {
    /// Nonzero requester-issued identity, retained unchanged across retries.
    pub request_id: u64,
    /// Nonzero warning producer run; prevents acknowledgment across source replacement.
    pub run_id: u64,
    /// Latest warning event observed when the completed page was captured.
    pub observed_event_serial: u64,
    /// Bitmask of requested widget/rule indices, at most 64 bits.
    pub rules: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
/// Producer's disjoint accepted/rejected partition of one request's rule mask.
///
/// # Examples
///
/// ```
/// use dashboard_core::warning_state::{CommandResult, WarningRequests};
/// let mut requests = WarningRequests::new();
/// let issued = requests.request(2, 8, 3);
/// assert!(issued.is_ok(), "command issued");
/// let split = CommandResult {
///     request_id: 1,
///     accepted: 1,
///     rejected: 2,
/// };
/// assert!(requests.complete(split), "each requested bit has a result");
/// ```
pub struct CommandResult {
    /// Request identity echoed by the producer; zero denotes no result.
    pub request_id: u64,
    /// Requested rules accepted for acknowledgment.
    pub accepted: u64,
    /// Requested rules rejected because their source/episode/state was ineligible.
    pub rejected: u64,
}
impl CommandResult {
    /// No completed request and no affected rules.
    pub const EMPTY: Self = Self {
        request_id: 0,
        accepted: 0,
        rejected: 0,
    };

    /// Returns total rejection of `command`, preserving its identity and complete rule mask.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::{CommandResult, WarningCommand};
    /// let command = WarningCommand {
    ///     request_id: 5,
    ///     run_id: 4,
    ///     observed_event_serial: 3,
    ///     rules: 7,
    /// };
    /// assert_eq!(
    ///     CommandResult::rejected(command),
    ///     CommandResult {
    ///         request_id: 5,
    ///         accepted: 0,
    ///         rejected: 7
    ///     },
    ///     "reject the entire requested mask"
    /// );
    /// ```
    #[inline]
    #[must_use = "Deliver the rejection to the request owner."]
    pub const fn rejected(command: WarningCommand) -> Self {
        Self {
            request_id: command.request_id,
            accepted: 0,
            rejected: command.rules,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Local admission failures; no request identity is consumed on these errors.
///
/// # Examples
///
/// ```
/// use dashboard_core::warning_state::{RequestError, WarningRequests};
/// let mut requests = WarningRequests::new();
/// assert_eq!(
///     requests.request(0, 0, 1),
///     Err(RequestError::InvalidRun),
///     "run zero is unbound"
/// );
/// assert_eq!(
///     requests.request(1, 0, 1).map(|command| command.request_id),
///     Ok(1),
///     "failure consumed no identity"
/// );
/// ```
pub enum RequestError {
    /// Another request still owns the sole pending slot.
    Busy,
    /// The monotonic request identity reached `u64::MAX` and cannot be reused.
    Exhausted,
    /// Source run zero is not an issued producer identity.
    InvalidRun,
    /// Completed presentation contained no warning rules to acknowledge.
    NoWarnings,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// User feedback distinguishing request dispatch from producer acknowledgment.
///
/// # Examples
///
/// ```
/// use dashboard_core::warning_state::{WarningFeedback, WarningRequests};
/// let mut requests = WarningRequests::new();
/// let sent = WarningFeedback::requested(requests.request(1, 7, 1));
/// assert_eq!(
///     sent,
///     WarningFeedback::Pending,
///     "dispatch alone does not acknowledge the warning"
/// );
/// ```
pub enum WarningFeedback {
    /// A request exists but has no matching producer result yet.
    Pending,
    /// A new action was refused while an earlier request remains pending.
    Busy,
    /// Producer accepted all requested rules.
    Accepted,
    /// Producer accepted some requested rules and rejected the remainder.
    Partial,
    /// No rule was accepted, or the pending request's source run was replaced.
    Rejected,
    /// No request could be made for the currently shown warning state.
    Unavailable,
}
impl WarningFeedback {
    /// Returns the static popup label for this dispatch/result state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::WarningFeedback;
    /// assert_eq!(
    ///     WarningFeedback::Partial.label(),
    ///     "PARTIAL ACK",
    ///     "some rules were rejected"
    /// );
    /// ```
    #[inline]
    #[must_use = "Show the outcome of the warning action."]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pending => "ACK PENDING",
            Self::Busy => "ACK BUSY / PENDING",
            Self::Accepted => "WARNINGS ACKED",
            Self::Partial => "PARTIAL ACK",
            Self::Rejected => "ACK REJECTED",
            Self::Unavailable => "NO SHOWN WARNINGS",
        }
    }

    /// Returns dispatch feedback for `result`: success is pending, busy remains
    /// busy, and all other admission errors become unavailable; this is not an acknowledgment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::{RequestError, WarningFeedback};
    /// assert_eq!(
    ///     WarningFeedback::requested(Err(RequestError::Busy)),
    ///     WarningFeedback::Busy,
    ///     "a prior request is pending"
    /// );
    /// assert_eq!(
    ///     WarningFeedback::requested(Err(RequestError::NoWarnings)),
    ///     WarningFeedback::Unavailable,
    ///     "no displayed rule"
    /// );
    /// ```
    #[inline]
    #[must_use = "Dispatch feedback and producer completion have different meanings."]
    pub const fn requested(result: Result<WarningCommand, RequestError>) -> Self {
        match result {
            Ok(_) => Self::Pending,
            Err(RequestError::Busy) => Self::Busy,
            Err(RequestError::Exhausted | RequestError::InvalidRun | RequestError::NoWarnings) => Self::Unavailable,
        }
    }
}
/// Acknowledgments belong to one monotonically advancing request sequence.
impl !Copy for WarningRequests {}

/// Caller retains exactly one request until its result arrives; retries reuse its bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::warning_state::{RequestError, WarningRequests};
/// let mut requests = WarningRequests::new();
/// let first = requests.request(3, 5, 1);
/// assert!(first.is_ok(), "first request admitted");
/// assert_eq!(
///     requests.request(3, 6, 2),
///     Err(RequestError::Busy),
///     "single pending slot"
/// );
/// assert_eq!(requests.pending(), first.ok(), "preserve the first command");
/// ```
#[derive(Default, Debug)]
pub struct WarningRequests {
    /// Last issued request identity; never decreases or wraps.
    last_id: u64,
    /// Sole in-flight command, preserved byte-for-byte for producer retries.
    pending: Option<WarningCommand>,
}
impl WarningRequests {
    /// Returns an idle requester whose first issued identity will be one.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::WarningRequests;
    /// let mut requests = WarningRequests::new();
    /// assert_eq!(requests.pending(), None, "idle at startup");
    /// assert_eq!(
    ///     requests.request(1, 0, 1).map(|command| command.request_id),
    ///     Ok(1),
    ///     "first identity"
    /// );
    /// ```
    #[inline]
    #[must_use = "Retain the requester across warning episodes."]
    pub const fn new() -> Self {
        Self {
            last_id: 0,
            pending: None,
        }
    }

    /// Returns a newly retained command for nonzero `run_id`, observed episode
    /// frontier `observed_event_serial` and rule bitmask `rules`. This low-level
    /// route allows an empty mask and does not verify presentation evidence.
    ///
    /// # Errors
    ///
    /// Returns [`RequestError::Busy`] before checking `run_id`. An idle requester
    /// rejects zero with [`RequestError::InvalidRun`] and refuses to wrap the last
    /// identity with [`RequestError::Exhausted`]. All failures leave state unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::{RequestError, WarningRequests};
    /// let mut requests = WarningRequests::new();
    /// assert_eq!(
    ///     requests.request(0, 1, 1),
    ///     Err(RequestError::InvalidRun),
    ///     "missing producer"
    /// );
    /// assert_eq!(
    ///     requests.request(1, 1, 0).map(|command| command.rules),
    ///     Ok(0),
    ///     "low-level empty mask is valid"
    /// );
    /// ```
    #[inline]
    pub fn request(
        &mut self,
        run_id: u64,
        observed_event_serial: u64,
        rules: u64,
    ) -> Result<WarningCommand, RequestError> {
        if self.pending.is_some() {
            return Err(RequestError::Busy);
        }
        if run_id == 0 {
            return Err(RequestError::InvalidRun);
        }
        let request_id = self.last_id.checked_add(1).ok_or(RequestError::Exhausted)?;
        let command = WarningCommand {
            request_id,
            run_id,
            observed_event_serial,
            rules,
        };
        self.last_id = request_id;
        self.pending = Some(command);
        Ok(command)
    }

    /// Returns a retained acknowledgment command for completed warning `page`.
    /// Supply metadata from the actual completed presentation.
    ///
    /// # Errors
    ///
    /// Rejects a busy owner first, then an empty mask with [`RequestError::NoWarnings`].
    /// Otherwise propagates the invalid run or identity exhaustion from [`Self::request`].
    /// Every failure preserves the current retry command and request identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::PresentedWarning;
    /// use dashboard_core::warning_state::{RequestError, WarningRequests};
    /// let mut requests = WarningRequests::new();
    /// assert_eq!(
    ///     requests.request_presented(PresentedWarning::default()),
    ///     Err(RequestError::NoWarnings),
    ///     "empty page"
    /// );
    /// let page = PresentedWarning {
    ///     run_id: 9,
    ///     event_serial: 2,
    ///     rules: 8,
    /// };
    /// let command = requests.request_presented(page);
    /// assert_eq!(
    ///     command.map(|item| item.observed_event_serial),
    ///     Ok(2),
    ///     "copy the completed frontier"
    /// );
    /// ```
    #[inline]
    pub fn request_presented(
        &mut self,
        page: PresentedWarning,
    ) -> Result<WarningCommand, RequestError> {
        if self.pending.is_some() {
            return Err(RequestError::Busy);
        }
        if page.rules == 0 {
            return Err(RequestError::NoWarnings);
        }
        self.request(page.run_id, page.event_serial, page.rules)
    }

    /// Caller first accepts the coherent snapshot into its current source owner.
    /// A replacement source cancels an old request without claiming producer success.
    /// Returns `None` while idle or awaiting an exact result in `snapshot`; returns
    /// feedback and clears pending state on a matching partition or run replacement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::warning_state::{WarningFeedback, WarningRequests};
    /// let mut requests = WarningRequests::new();
    /// assert_eq!(requests.observe(&DashboardSnapshot::EMPTY), None, "idle");
    /// assert!(requests.request(7, 5, 1).is_ok(), "one command in flight");
    /// assert_eq!(
    ///     requests.observe(&DashboardSnapshot::EMPTY),
    ///     Some(WarningFeedback::Rejected),
    ///     "lost run identity"
    /// );
    /// assert_eq!(requests.pending(), None, "retired after replacement");
    /// ```
    #[inline]
    pub fn observe(
        &mut self,
        snapshot: &DashboardSnapshot,
    ) -> Option<WarningFeedback> {
        let command = self.pending?;
        if snapshot.warning_run_id() != Some(command.run_id) {
            self.pending = None;
            return Some(WarningFeedback::Rejected);
        }
        let result = snapshot.warning_command_result();
        if !self.complete(result) {
            return None;
        }
        Some(if result.accepted == 0 {
            WarningFeedback::Rejected
        } else if result.rejected == 0 {
            WarningFeedback::Accepted
        } else {
            WarningFeedback::Partial
        })
    }

    /// Returns the retained retry command, or `None` when no request is outstanding.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::WarningRequests;
    /// let mut requests = WarningRequests::new();
    /// assert_eq!(requests.pending(), None, "idle");
    /// let issued = requests.request(1, 9, 2);
    /// assert!(matches!(issued, Ok(command) if requests.pending() == Some(command)), "same command on retry");
    /// ```
    #[inline]
    #[must_use = "A pending command must be retried with the same identity."]
    pub const fn pending(&self) -> Option<WarningCommand> { self.pending }

    /// Returns `true` and clears pending state only if `result` echoes its identity
    /// and disjointly partitions exactly the requested mask. Otherwise leaves state
    /// unchanged. Source-run validation belongs to [`Self::observe`] or the caller.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::warning_state::{CommandResult, WarningRequests};
    /// let mut requests = WarningRequests::new();
    /// assert!(requests.request(3, 5, 3).is_ok(), "two rules pending");
    /// let invalid = CommandResult {
    ///     request_id: 1,
    ///     accepted: 1,
    ///     rejected: 1,
    /// };
    /// assert!(!requests.complete(invalid), "overlapping masks");
    /// let partition = CommandResult {
    ///     request_id: 1,
    ///     accepted: 1,
    ///     rejected: 2,
    /// };
    /// assert!(requests.complete(partition), "disjoint complete response");
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        result: CommandResult,
    ) -> bool {
        if self.pending.is_some_and(|command| {
            command.request_id == result.request_id
                && result.accepted & result.rejected == 0
                && result.accepted | result.rejected == command.rules
        }) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}
/// Producer-owned attention gate. The rule remains visible during a snooze.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::Status;
/// use dashboard_core::warning_state::{Attention, WarningEligibility};
/// let active = WarningEligibility {
///     status: Status::Active,
///     latched: false,
///     cleared: false,
///     acknowledged: true,
///     attention_gate: Attention::Snoozed,
/// };
/// assert!(active.visible(), "keep the active warning");
/// assert!(!active.attention(), "suppress attention until expiry");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// Apply normal visibility policy.
    Enabled,
    /// Suppress attention until the producer observes expiration.
    Snoozed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Current rule qualification plus persistent latch, acknowledgment and snooze state.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::Status;
/// use dashboard_core::warning_state::{Attention, WarningEligibility};
/// let rule = WarningEligibility {
///     status: Status::Active,
///     latched: false,
///     cleared: false,
///     acknowledged: false,
///     attention_gate: Attention::Snoozed,
/// };
/// assert!(rule.visible(), "the warning remains displayed");
/// assert!(!rule.attention(), "snoozed for now");
/// ```
pub struct WarningEligibility {
    /// Threshold result after data qualification, including unavailable data.
    pub status: Status,
    /// Episode retained until its configured clear/acknowledgment conditions hold.
    pub latched: bool,
    /// The retained episode has met its clear condition.
    pub cleared: bool,
    /// The current episode was explicitly acknowledged.
    pub acknowledged: bool,
    /// Whether a temporary snooze is still in effect at publication.
    pub attention_gate: Attention,
}
impl WarningEligibility {
    /// Returns whether active threshold state or a retained latch remains visible, including snooze.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Status;
    /// use dashboard_core::warning_state::{Attention, WarningEligibility};
    /// let rule = WarningEligibility {
    ///     status: Status::Normal,
    ///     latched: true,
    ///     cleared: true,
    ///     acknowledged: false,
    ///     attention_gate: Attention::Enabled,
    /// };
    /// assert!(
    ///     rule.visible(),
    ///     "the retained latch outlives the threshold condition"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check whether the warning remains displayed."]
    pub const fn visible(self) -> bool { self.latched || matches!(self.status, Status::Active) }

    /// Returns whether visible state requires attention now; snooze suppresses attention only.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Status;
    /// use dashboard_core::warning_state::{Attention, WarningEligibility};
    /// let rule = WarningEligibility {
    ///     status: Status::Active,
    ///     latched: false,
    ///     cleared: false,
    ///     acknowledged: false,
    ///     attention_gate: Attention::Snoozed,
    /// };
    /// assert!(!rule.attention(), "snooze suppresses attention");
    /// let awake = WarningEligibility {
    ///     attention_gate: Attention::Enabled,
    ///     ..rule
    /// };
    /// assert!(awake.attention(), "attention resumes when snooze expires");
    /// ```
    #[inline]
    #[must_use = "Use current attention state for indications."]
    pub const fn attention(self) -> bool { self.visible() && matches!(self.attention_gate, Attention::Enabled) }

    /// Returns the highest-priority explanatory state label, or empty text for no retained state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Status;
    /// use dashboard_core::warning_state::{Attention, WarningEligibility};
    /// let rule = WarningEligibility {
    ///     status: Status::Unavailable,
    ///     latched: true,
    ///     cleared: false,
    ///     acknowledged: true,
    ///     attention_gate: Attention::Enabled,
    /// };
    /// assert_eq!(
    ///     rule.label(),
    ///     "LATCHED / DATA STALE",
    ///     "missing data outranks acknowledgment"
    /// );
    /// ```
    #[inline]
    #[must_use = "Keep retained and unavailable data distinguishable."]
    pub const fn label(self) -> &'static str {
        if self.latched && matches!(self.status, Status::Unavailable) {
            "LATCHED / DATA STALE"
        } else if self.latched && self.cleared {
            "CLEARED / ACK"
        } else if matches!(self.status, Status::Active) && self.acknowledged {
            "ACTIVE / ACKNOWLEDGED"
        } else if matches!(self.status, Status::Active) {
            "ACTIVE"
        } else if self.latched {
            "LATCHED"
        } else if self.acknowledged {
            "ACKNOWLEDGED"
        } else {
            ""
        }
    }
}
/// Keeps the cross-owner command payload at its four-u64 footprint.
const _: () = assert!(
    size_of::<WarningCommand>() == 32,
    "warning commands must remain four 64-bit words"
);

#[cfg(test)]
/// Request identity exhaustion and sole-owner regressions.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Verify the final identity can complete but is never wrapped or overwritten by a retry.
    ///
    /// # Errors
    ///
    /// Return a rejected final command, reused identity, or lost pending state.
    #[test]
    fn request_exhaustion_never_wraps_or_overwrites_pending() -> Result<(), String> {
        let mut requests = WarningRequests {
            last_id: u64::MAX - 1,
            pending: None,
        };
        let command = requests.request(1, 1, 1).checked()?;
        check_eq!(command.request_id, u64::MAX);
        check_eq!(requests.request(1, 1, 1), Err(RequestError::Busy));
        check!(requests.complete(CommandResult {
            request_id: u64::MAX,
            accepted: 1,
            rejected: 0
        }));
        check_eq!(requests.request(1, 1, 1), Err(RequestError::Exhausted));
        check_eq!(requests.pending(), None);
        Ok(())
    }

    /// Reject overlapping, incomplete, extra and stale partitions until a complete echo arrives.
    ///
    /// # Errors
    ///
    /// Return unexpected admission or loss of the original request evidence.
    #[test]
    fn partition_and_identity_must_match_before_retirement() -> Result<(), String> {
        let mut requests = WarningRequests::new();
        let command = requests.request(5, 12, 0b101).checked()?;
        for (request_id, accepted, rejected) in [(0, 1, 4), (2, 1, 4), (1, 5, 4), (1, 1, 0), (1, 3, 4)] {
            check!(!requests.complete(CommandResult {
                request_id,
                accepted,
                rejected
            }));
            check_eq!(requests.pending(), Some(command));
        }
        let partition = CommandResult {
            request_id: 1,
            accepted: 1,
            rejected: 4,
        };
        check!(requests.complete(partition));
        check!(!requests.complete(partition));
        check_eq!(requests.pending(), None);
        check_eq!(requests.request(5, 13, 0).checked()?.request_id, 2);
        Ok(())
    }

    /// The completed-page path prioritizes pending work over empty evidence and invalid runs.
    ///
    /// # Errors
    ///
    /// Return the first unexpected rejection or a changed identity after failed admission.
    #[test]
    fn presented_request_admission_preserves_precedence() -> Result<(), String> {
        let mut requests = WarningRequests::new();
        let empty = PresentedWarning::default();
        check_eq!(requests.request_presented(empty), Err(RequestError::NoWarnings));
        let unbound = PresentedWarning { rules: 1, ..empty };
        check_eq!(requests.request_presented(unbound), Err(RequestError::InvalidRun));
        let page = PresentedWarning {
            run_id: 3,
            event_serial: 0,
            rules: 1_u64 << 63_u32,
        };
        let admitted = requests.request_presented(page).checked()?;
        check_eq!(admitted.request_id, 1);
        check_eq!(admitted.rules, page.rules);
        check_eq!(requests.request_presented(empty), Err(RequestError::Busy));
        check_eq!(requests.request(0, 0, 0), Err(RequestError::Busy));
        check_eq!(requests.pending(), Some(admitted));
        check_eq!(
            requests.observe(&DashboardSnapshot::EMPTY),
            Some(WarningFeedback::Rejected)
        );
        check_eq!(requests.observe(&DashboardSnapshot::EMPTY), None);
        Ok(())
    }
}
