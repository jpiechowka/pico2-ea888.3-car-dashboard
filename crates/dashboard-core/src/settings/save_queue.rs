//! Single-owner coalescing and finite retry policy. Tickets are immutable, move
//! only, and must be returned to the policy instance that issued them.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::render::FpsMode;
//! use dashboard_core::settings::Settings;
//! use dashboard_core::settings::policy::{Policy, Status};
//! let mut policy = Policy::new(Settings::default(), 0);
//! let desired = Settings::new(100, 100, true, FpsMode::Off);
//! assert_eq!(desired.map(Settings::boost_psi), Some(true), "request PSI");
//! if let Some(value) = desired {
//!     assert_eq!(policy.set(value, 1), Ok(()), "mark dirty");
//! }
//! let permit = policy.begin(2001);
//! assert!(matches!(permit, Ok(Some(_))), "debounce elapsed");
//! assert_eq!(policy.status(), Status::Saving, "ticket outstanding");
//! ```
use core::fmt;

use super::Settings;

/// Minimum milliseconds since the latest desired-setting change before saving.
const DEBOUNCE_MS: u64 = 2_000;
/// Minimum milliseconds between save-attempt starts, including failed attempts.
const MIN_INTERVAL_MS: u64 = 30_000;
/// Maximum attempts for one desired-state episode; a new desired value resets the count.
const MAX_ATTEMPTS: u8 = 3;

/// Persistence feedback derived from policy state; uncertainty takes precedence over dirtiness.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::policy::Status;
/// assert_eq!(Status::Clean.label(false), "DEFAULT", "no committed record");
/// assert_eq!(Status::Clean.label(true), "SAVED", "durable preferences");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Desired settings equal the verified baseline with no uncertain outcome.
    Clean,
    /// Desired settings differ from baseline and no attempt is active.
    Dirty,
    /// One immutable save ticket is outstanding.
    Saving,
    /// Last attempt failed verification; a write may nevertheless have occurred.
    Failed,
    /// Persistence is disabled or a terminal clock/identity fault prevents further attempts.
    Disabled,
}
impl Status {
    /// Returns `self`'s compact UI label; `has_record` distinguishes SAVED from DEFAULT
    /// only for Clean. Other states do not claim any particular flash contents.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::policy::Status;
    /// assert_eq!(
    ///     Status::Failed.label(true),
    ///     "FAILED",
    ///     "uncertain state takes priority"
    /// );
    /// ```
    #[must_use = "report the durable state"]
    #[inline]
    pub const fn label(
        self,
        has_record: bool,
    ) -> &'static str {
        match self {
            Self::Clean if has_record => "SAVED",
            Self::Clean => "DEFAULT",
            Self::Dirty => "UNSAVED",
            Self::Saving => "SAVING",
            Self::Failed => "FAILED",
            Self::Disabled => "VOLATILE",
        }
    }
}

/// Policy coordination failure, independent of the storage adapter's write error.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::Settings;
/// use dashboard_core::settings::policy::{Policy, PolicyError};
/// let mut policy = Policy::new(Settings::default(), 0);
/// assert!(matches!(policy.begin(2), Ok(None)), "no edits");
/// assert!(
///     matches!(policy.begin(1), Err(PolicyError::Clock)),
///     "clock reversal"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// Time moved backwards; persistence is permanently disabled for this instance.
    Clock,
    /// Ticket identity exhausted; no old ID is reused.
    Exhausted,
    /// Completion ticket does not match this policy's outstanding identity.
    StaleTicket,
}

/// One owner commits the frozen settings generation and returns this ticket once.
impl !Copy for SaveTicket {}

/// Move-only immutable desired-state snapshot; return to the issuing policy exactly once.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::policy::{Policy,SaveTicket};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::settings::Settings;
/// let mut policy=Policy::new(Settings::default(),0);
/// let desired=Settings::new(100,100,true,FpsMode::Off);
/// assert_eq!(desired.map(Settings::boost_psi),Some(true),"request PSI");
/// if let Some(value)=desired {
///  assert_eq!(policy.set(value,1),Ok(()),"mark dirty");
/// }
/// let permit=policy.begin(2001);
/// assert!(matches!(permit,Ok(Some(ticket)) if SaveTicket::settings(&ticket).boost_psi()),"immutable PSI preference");
/// ```
#[derive(Debug)]
pub struct SaveTicket {
    /// Checked nonreused identity within its issuing policy.
    id: u64,
    /// Exact settings to write, unaffected by later edits to desired state.
    settings: Settings,
}
impl SaveTicket {
    /// Consumes the one-shot ticket, returning its identifier and the exact submitted settings.
    ///
    /// A stale completion cannot retire the newer in-flight save.
    /// See [`exhausted_and_replayed_ticket_cannot_start_or_acknowledge_another_save`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings/save_queue.rs).
    const fn into_parts(self) -> (u64, Settings) { (self.id, self.settings) }

    /// Returns `self`'s immutable settings snapshot for the journal transaction.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::policy::{Policy,SaveTicket};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// let mut policy=Policy::new(Settings::default(),0);
    /// let desired=Settings::new(100,100,true,FpsMode::Off);
    /// assert_eq!(desired.map(Settings::boost_psi),Some(true),"request PSI");
    /// if let Some(value)=desired {
    ///  assert_eq!(policy.set(value,1),Ok(()),"mark dirty");
    /// }
    /// let permit=policy.begin(2001);
    /// assert_eq!(policy.set(Settings::default(),2002),Ok(()),"later edit");
    /// assert!(matches!(permit,Ok(Some(ticket)) if SaveTicket::settings(&ticket).boost_psi()),"preserve original edit");
    /// ```
    #[must_use = "save the immutable snapshot"]
    #[inline]
    pub const fn settings(&self) -> Settings { self.settings }
}

/// Do not duplicate the active journal ticket issuer or its retry deadlines.
impl !Copy for Policy {}

/// Single-owner bounded coalescing/retry state; does not perform flash operations itself.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::settings::Settings;
/// use dashboard_core::settings::policy::{Policy, Status};
/// let mut policy = Policy::new(Settings::default(), 0);
/// let desired = Settings::new(100, 100, true, FpsMode::Off);
/// assert_eq!(desired.map(Settings::boost_psi), Some(true), "request PSI");
/// if let Some(value) = desired {
///     assert_eq!(policy.set(value, 1), Ok(()), "mark dirty");
/// }
/// assert_eq!(policy.status(), Status::Dirty, "waiting to persist");
/// ```
pub struct Policy {
    /// Latest requested runtime persistence state.
    desired: Settings,
    /// Last verified successful settings or initial caller-supplied baseline.
    saved: Settings,
    /// Monotonic milliseconds of the latest desired-value change.
    changed_at: u64,
    /// Most recently admitted caller time in milliseconds.
    last_now: u64,
    /// Milliseconds when the most recent attempt began, including failed attempts.
    last_attempt: Option<u64>,
    /// Last allocated immutable ticket identity, checked before incrementing.
    next_id: u64,
    /// Outstanding ticket identity; prevents overlapping saves.
    in_flight: Option<u64>,
    /// Attempts since desired state last changed, at most three.
    attempts: u8,
    /// Failed verification left actual persisted state unknown, even after reverting desired values.
    uncertain: bool,
    /// Caller permits persistence; false still allows tracking desired changes.
    enabled: bool,
    /// Latched clock/exhaustion fault blocking future persistence operations.
    fault: Option<PolicyError>,
}
impl Policy {
    /// Returns an enabled policy with caller-trusted baseline `initial` at monotonic
    /// `now` milliseconds. Starts Clean with no pending save; does not inspect flash.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, Status};
    /// let policy = Policy::new(Settings::default(), 0);
    /// assert_eq!(policy.status(), Status::Clean, "no pending save");
    /// ```
    #[must_use = "keep one issuer for this journal"]
    #[inline]
    pub const fn new(
        initial: Settings,
        now: u64,
    ) -> Self {
        Self {
            desired: initial,
            saved: initial,
            changed_at: now,
            last_now: now,
            last_attempt: None,
            next_id: 0,
            in_flight: None,
            attempts: 0,
            uncertain: false,
            enabled: true,
            fault: None,
        }
    }

    /// Returns volatile-only policy for baseline `initial` at monotonic `now` milliseconds.
    /// Desired edits remain trackable but no save ticket can be issued.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, Status};
    /// let policy = Policy::disabled(Settings::default(), 0);
    /// assert_eq!(policy.status(), Status::Disabled, "volatile only");
    /// ```
    #[must_use = "retain volatile mode without saving"]
    #[inline]
    pub const fn disabled(
        initial: Settings,
        now: u64,
    ) -> Self {
        Self {
            enabled: false,
            ..Self::new(initial, now)
        }
    }

    /// Advances `self` to monotonic `now` milliseconds, returning unit or the latched
    /// fault. Time reversal latches Clock permanently; it does not clear an outstanding ticket.
    ///
    /// # Errors
    ///
    /// Clock reversal latches `Clock`. Any prior terminal fault takes precedence.
    ///
    /// Moving backwards from 10 ms to 9 ms disables all future attempts.
    /// See [`clock_reversal_is_sticky`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings/save_queue.rs).
    const fn clock(
        &mut self,
        now: u64,
    ) -> Result<(), PolicyError> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        if now < self.last_now {
            self.fault = Some(PolicyError::Clock);
            return Err(PolicyError::Clock);
        }
        self.last_now = now;
        Ok(())
    }

    /// Replaces `self`'s requested `desired` settings at monotonic `now` milliseconds,
    /// returning unit after clock admission. A changed value restarts debounce and the
    /// attempt count without changing saved baseline, uncertainty or an in-flight ticket.
    /// Clock/fault rejection leaves desired state unchanged.
    ///
    /// # Errors
    ///
    /// Regressed time or a prior terminal fault prevents the desired change.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, PolicyError};
    /// let mut policy = Policy::new(Settings::default(), 0);
    /// assert_eq!(policy.set(Settings::default(), 5), Ok(()), "same value");
    /// assert_eq!(
    ///     policy.set(Settings::default(), 4),
    ///     Err(PolicyError::Clock),
    ///     "clock reversal"
    /// );
    /// ```
    #[inline]
    pub fn set(
        &mut self,
        desired: Settings,
        now: u64,
    ) -> Result<(), PolicyError> {
        self.clock(now)?;
        if desired != self.desired {
            self.desired = desired;
            self.changed_at = now;
            self.attempts = 0;
        }
        Ok(())
    }

    /// Returns `self`'s feedback with priority Disabled, Saving, Failed, Dirty, Clean.
    /// Equal desired/saved values cannot clear a previously uncertain write outcome.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, Status};
    /// let mut policy = Policy::new(Settings::default(), 0);
    /// let desired = Settings::new(100, 100, true, FpsMode::Off);
    /// assert_eq!(desired.map(Settings::boost_psi), Some(true), "request PSI");
    /// if let Some(value) = desired {
    ///     assert_eq!(policy.set(value, 1), Ok(()), "mark dirty");
    /// }
    /// let permit = policy.begin(2001);
    /// assert!(matches!(permit, Ok(Some(_))), "save in flight");
    /// assert_eq!(policy.status(), Status::Saving, "no premature success");
    /// ```
    #[must_use = "report pending or failed saves"]
    #[inline]
    pub fn status(&self) -> Status {
        if !self.enabled || self.fault.is_some() {
            Status::Disabled
        } else if self.in_flight.is_some() {
            Status::Saving
        } else if self.uncertain {
            Status::Failed
        } else if self.desired != self.saved {
            Status::Dirty
        } else {
            Status::Clean
        }
    }

    /// Returns one immutable save ticket for `self` at monotonic `now` milliseconds,
    /// or `None` when disabled, already saving, clean, retry-exhausted, inside two-second
    /// debounce or inside the 30-second attempt interval. Admitted attempts consume one
    /// of three retries and a checked identity before I/O; terminal clock/ID errors propagate.
    ///
    /// # Errors
    ///
    /// A reversed clock, exhausted ticket counter or prior terminal fault disables future attempts.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, PolicyError};
    /// let mut policy = Policy::new(Settings::default(), 0);
    /// let desired = Settings::new(100, 100, true, FpsMode::Off);
    /// assert_eq!(desired.map(Settings::boost_psi), Some(true), "request PSI");
    /// if let Some(value) = desired {
    ///     assert_eq!(policy.set(value, 1), Ok(()), "mark dirty");
    /// }
    /// assert!(
    ///     matches!(policy.begin(2000), Ok(None)),
    ///     "one millisecond early"
    /// );
    /// assert!(
    ///     matches!(policy.begin(2001), Ok(Some(_))),
    ///     "debounce elapsed"
    /// );
    /// assert!(
    ///     matches!(policy.begin(2000), Err(PolicyError::Clock)),
    ///     "no backwards polling"
    /// );
    /// ```
    #[inline]
    pub fn begin(
        &mut self,
        now: u64,
    ) -> Result<Option<SaveTicket>, PolicyError> {
        self.clock(now)?;
        // Both timestamps originate from accepted calls to clock, so neither can exceed now.
        if !self.enabled
            || self.in_flight.is_some()
            || (self.desired == self.saved && !self.uncertain)
            || self.attempts >= MAX_ATTEMPTS
            || now.strict_sub(self.changed_at) < DEBOUNCE_MS
            || self
                .last_attempt
                .is_some_and(|last| now.strict_sub(last) < MIN_INTERVAL_MS)
        {
            return Ok(None);
        }
        let Some(id) = self.next_id.checked_add(1) else {
            self.fault = Some(PolicyError::Exhausted);
            return Err(PolicyError::Exhausted);
        };
        self.next_id = id;
        self.in_flight = Some(id);
        self.last_attempt = Some(now);
        self.attempts = self.attempts.strict_add(1);
        Ok(Some(SaveTicket {
            id,
            settings: self.desired,
        }))
    }

    /// Failed readback does not prove nothing was written. Keep uncertainty
    /// until a verified transaction, including when UI reverts to old settings.
    /// Consumes issuing-policy `ticket` at monotonic `now`, using `success` only for a
    /// fully verified journal result. Returns unit after releasing the fence and updating
    /// baseline/uncertainty. A stale ticket is rejected before clock mutation; a clock
    /// fault leaves the fence retained and disables subsequent saves.
    ///
    /// # Errors
    ///
    /// Rejects a mismatched ID without clearing the outstanding save. Clock faults stop further attempts.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::settings::policy::{Policy, PolicyError, Status};
    /// let mut policy = Policy::new(Settings::default(), 0);
    /// let desired = Settings::new(100, 100, true, FpsMode::Off);
    /// assert_eq!(desired.map(Settings::boost_psi), Some(true), "request PSI");
    /// if let Some(value) = desired {
    ///     assert_eq!(policy.set(value, 1), Ok(()), "mark dirty");
    /// }
    /// let permit = policy.begin(2001);
    /// assert!(matches!(permit, Ok(Some(_))), "save in flight");
    /// if let Ok(Some(ticket)) = permit {
    ///     assert_eq!(
    ///         policy.finish(ticket, true, 2000),
    ///         Err(PolicyError::Clock),
    ///         "completion predates attempt"
    ///     );
    ///     assert_eq!(policy.status(), Status::Disabled, "no retry");
    /// }
    /// ```
    #[inline]
    pub fn finish(
        &mut self,
        ticket: SaveTicket,
        success: bool,
        now: u64,
    ) -> Result<(), PolicyError> {
        let (id, settings) = ticket.into_parts();
        if self.in_flight != Some(id) {
            return Err(PolicyError::StaleTicket);
        }
        self.clock(now)?;
        self.in_flight = None;
        if success {
            self.saved = settings;
            self.uncertain = false;
        } else {
            self.uncertain = true;
        }
        Ok(())
    }
}

impl fmt::Debug for Policy {
    /// Report pending save state without exposing either settings snapshot.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A second attempt reports its count without exposing stored preferences.
    /// See [`exhausted_and_replayed_ticket_cannot_start_or_acknowledge_another_save`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings/save_queue.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Policy")
            .field("enabled", &self.enabled)
            .field("attempts", &self.attempts)
            .field("uncertain", &self.uncertain)
            .field("in_flight_is_some", &self.in_flight.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Offline checks for immutable persistence tickets and monotonic clock faults.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use super::*;
    use crate::redraw::FpsMode;
    /// Preserves the first fault and prevents a stale completion from consuming a new ticket.
    ///
    /// # Panics
    ///
    /// Panics on changed admission, stale acceptance, unintended retry or diagnostics exposing settings.
    #[test]
    fn exhausted_and_replayed_ticket_cannot_start_or_acknowledge_another_save() {
        let mut policy = Policy::new(Settings::default(), 0);
        let desired = Settings::new(50, 100, false, FpsMode::Off);
        assert_eq!(desired.map(Settings::brightness), Some(50));
        if let Some(settings) = desired {
            assert_eq!(policy.set(settings, 0), Ok(()));
        }
        let first = policy.begin(2000);
        assert!(matches!(first, Ok(Some(_))));
        if let Ok(Some(ticket)) = first {
            let stale = SaveTicket {
                id: ticket.id,
                settings: Settings::default(),
            };
            assert_eq!(policy.finish(ticket, false, 2001), Ok(()));
            let next = policy.begin(32000);
            assert!(matches!(next, Ok(Some(_))));
            if let Ok(Some(current)) = next {
                assert_eq!(policy.finish(stale, true, 32000), Err(PolicyError::StaleTicket));
                assert_eq!(policy.status(), Status::Saving);
                let summary = format!("{policy:?}");
                assert!(summary.contains("attempts: 2"));
                assert!(!summary.contains("brightness"));
                assert_eq!(policy.finish(current, false, 32001), Ok(()));
            }
        }
        policy.next_id = u64::MAX;
        assert_eq!(policy.begin(62000).err(), Some(PolicyError::Exhausted));
        assert_eq!(policy.status(), Status::Disabled);
    }

    /// Rejects clock reversal even when the policy has nothing to save.
    ///
    /// # Panics
    ///
    /// Panics if backwards time permits saving or a later timestamp clears the fault.
    #[test]
    fn clock_reversal_is_sticky() {
        let mut policy = Policy::new(Settings::default(), 10);
        assert_eq!(policy.begin(9).err(), Some(PolicyError::Clock));
        assert_eq!(policy.begin(11).err(), Some(PolicyError::Clock));
        assert_eq!(policy.status(), Status::Disabled);
    }
}
