//! Partial UART write ownership through software flush and hardware-idle observation.
//!
//! One bounded UART write, software flush, then hardware BUSY-clear.
//! Contains no DMA or borrowed user buffer. The owner preserves this state
//! across cancelled, side-effect-free Pending buffered-UART polls.
use core::fmt;

/// Maximum copied command bytes, below the reviewed bridge's 30-byte input array.
pub const MAX_BYTES: usize = 24;
/// Inclusive total write/flush/BUSY-clear budget in milliseconds, including abort drain.
pub const DEADLINE_MS: u64 = 100;

/// Admission or progress failure; clock/count/timeout faults permanently quarantine this pump.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
/// let mut pump = Pump::<u8>::new();
/// assert_eq!(pump.start(1, b"", 0), Err(Error::Length), "empty command");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Empty command or more than `MAX_BYTES`; no command admitted.
    Length,
    /// A prior command or abort drain is still active.
    Busy,
    /// Completion does not match the current phase; transfer remains unchanged.
    Phase,
    /// Monotonic time regressed; pump quarantined.
    Clock,
    /// Original transfer age exceeded `DEADLINE_MS`; pump quarantined.
    Timeout,
    /// Successful write reported zero or more than the offered suffix; pump quarantined.
    WriteCount,
    /// A prior terminal fault prevents all further work on this instance.
    Quarantined,
}
/// Next bounded owner action; merely obtaining it does not advance the transfer.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::serial_tx::{Pump, Work};
/// let mut pump = Pump::<u8>::new();
/// assert_eq!(pump.work(0), Ok(Work::Idle), "no transfer");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum Work<'transfer> {
    /// No transfer or drain is active.
    Idle,
    /// Copy this suffix into the UART's software buffer, then report the actual count.
    Write(
        /// Pump-owned unsent bytes, valid for this borrow only.
        &'transfer [u8],
    ),
    /// Wait for the software transmit ring to empty.
    Flush,
    /// Wait until the hardware UART BUSY flag is clear.
    WaitIdle,
}
/// Terminal result after software flush and owner-observed hardware idle.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::serial_tx::{Completion, Pump};
/// let mut pump = Pump::<u8>::new();
/// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
/// assert_eq!(pump.abort(1), Ok(()), "stop enqueueing");
/// assert_eq!(pump.flushed(2), Ok(()), "drain software ring");
/// assert_eq!(pump.wire_idle(3), Ok(Completion::Aborted), "no sent token");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum Completion<T> {
    /// Full command drained; returns its original caller token.
    Sent(
        /// Original token, never returned for an aborted command.
        T,
    ),
    /// Abort drain completed; the original token was discarded.
    Aborted,
}
/// Ordered progress from buffer copying through hardware completion.
#[derive(Clone, Copy)]
enum Phase {
    /// Copying the not-yet-queued suffix.
    Write,
    /// Awaiting empty software TX ring.
    Flush,
    /// Awaiting hardware BUSY clear.
    WaitIdle,
}
/// One copied command and its immutable overall deadline origin.
struct Transfer<T> {
    /// Caller completion identity, cleared immediately on abort.
    token: Option<T>,
    /// Next operation the port owner must complete.
    phase: Phase,
    /// Admission time in monotonic milliseconds, retained across aborts.
    started: u64,
    /// Bytes already copied into the software transmit ring.
    at: usize,
    /// Original command length in 1..=`MAX_BYTES`.
    len: usize,
}
/// Exclusive UART-write progress with owned bytes and permanent fault quarantine.
///
/// Dropping a port poll is permitted only if Pending copied no bytes; dropping this
/// pump cannot stop bytes already queued in hardware.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
/// let mut pump = Pump::<u8>::new();
/// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
/// assert_eq!(pump.wrote(3, 1), Err(Error::WriteCount), "excess progress");
/// assert!(pump.quarantined(), "cannot reuse the port");
/// ```
pub struct Pump<T> {
    /// Bounded command storage; only the active transfer prefix is meaningful.
    bytes: [u8; MAX_BYTES],
    /// Active full transmission or abort drain; None means no acknowledged work.
    transfer: Option<Transfer<T>>,
    /// Last successful clock observation in milliseconds.
    last_ms: u64,
    /// Sticky ambiguity after loss/timeout; no local reset API clears it.
    quarantined: bool,
}
impl<T: Copy> Default for Pump<T> {
    /// Returns a fresh idle pump, as `new`.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl<T: Copy> Pump<T> {
    /// Returns an idle, unquarantined pump with initial clock zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::Pump;
    /// let pump = Pump::<u8>::new();
    /// assert!(!pump.active(), "no pending write");
    /// ```
    #[must_use = "Retain the pump to track partial writes and terminal state."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            bytes: [0; MAX_BYTES],
            transfer: None,
            last_ms: 0,
            quarantined: false,
        }
    }

    /// Returns whether a command or abort drain still requires port work.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::Pump;
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.wrote(2, 1), Ok(()), "accepted bytes");
    /// assert!(pump.active(), "flush and idle still required");
    /// ```
    #[must_use = "Check for pending writes or drain completion."]
    #[inline]
    pub const fn active(&self) -> bool { self.transfer.is_some() }

    /// Returns the sticky fault state; idle alone does not imply usable hardware.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.work(101), Err(Error::Timeout), "past deadline");
    /// assert!(pump.quarantined(), "terminal timeout");
    /// ```
    #[must_use = "Reject further commands after a terminal fault."]
    #[inline]
    pub const fn quarantined(&self) -> bool { self.quarantined }

    /// Forgets local transfer/token and permanently refuses new work; queued bytes may still transmit.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// pump.quarantine();
    /// assert_eq!(
    ///     pump.start(2, b"B", 1),
    ///     Err(Error::Quarantined),
    ///     "no restart"
    /// );
    /// ```
    #[inline]
    pub const fn quarantine(&mut self) {
        // Already queued bytes may still leave hardware, so never enqueue a new
        // command or pretend the port has been resynchronized after a timeout.
        self.quarantined = true;
        self.transfer = None;
    }

    /// Quarantines the pump and returns `error` for any caller result type.
    ///
    /// A flush one millisecond late permanently revokes completion. See
    /// [`partial_abort_keeps_original_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/serial_tx.rs).
    ///
    /// # Errors
    /// Always returns the supplied error after permanently quarantining the pump.
    const fn fail<R>(
        &mut self,
        error: Error,
    ) -> Result<R, Error> {
        self.quarantine();
        Err(error)
    }

    /// Checks monotonic `now` in milliseconds and the inclusive original transfer deadline.
    /// Returns success while usable; reversal/expiry quarantines, existing quarantine persists.
    ///
    /// A transfer starting at 10 ms can still drain at 110 ms. See
    /// [`partial_abort_keeps_original_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/serial_tx.rs).
    ///
    /// # Errors
    /// Rejects quarantine, reversed time or expiration of the original transfer deadline.
    fn check(
        &mut self,
        now: u64,
    ) -> Result<(), Error> {
        if self.quarantined {
            return Err(Error::Quarantined);
        }
        if now < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now;
        if self
            .transfer
            .as_ref()
            .is_some_and(|tx| now.saturating_sub(tx.started) > DEADLINE_MS)
        {
            return self.fail(Error::Timeout);
        }
        Ok(())
    }

    /// Copies nonempty `bytes` of at most `MAX_BYTES` and binds completion `token` at
    /// monotonic `now` in milliseconds. Returns success after admission; busy/length/
    /// quarantine rejection preserves state, while clock reversal quarantines it.
    ///
    /// # Errors
    /// Rejects quarantine, overlap, invalid lengths or reversed time without starting a transfer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.start(2, b"C", 1), Err(Error::Busy), "overlap rejected");
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        token: T,
        bytes: &[u8],
        now: u64,
    ) -> Result<(), Error> {
        if self.quarantined {
            return Err(Error::Quarantined);
        }
        if self.active() {
            return Err(Error::Busy);
        }
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err(Error::Length);
        }
        self.check(now)?;
        self.bytes
            .get_mut(..bytes.len())
            .ok_or(Error::Length)?
            .copy_from_slice(bytes);
        self.transfer = Some(Transfer {
            token: Some(token),
            phase: Phase::Write,
            started: now,
            at: 0,
            len: bytes.len(),
        });
        Ok(())
    }

    /// Returns the next port operation after checking monotonic `now` in milliseconds;
    /// no bytes or phase are advanced. Deadline/clock failure quarantines the pump.
    ///
    /// # Errors
    /// Rejects quarantine, reversed time, an expired transfer or an inconsistent pending range.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump, Work};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.wrote(1, 1), Ok(()), "partial write");
    /// assert_eq!(pump.work(100), Ok(Work::Write(b"B")), "unwritten suffix");
    /// assert_eq!(pump.work(101), Err(Error::Timeout), "original deadline");
    /// ```
    #[inline]
    pub fn work(
        &mut self,
        now: u64,
    ) -> Result<Work<'_>, Error> {
        self.check(now)?;
        Ok(match self.transfer.as_ref() {
            None => Work::Idle,
            Some(tx) => {
                match tx.phase {
                    Phase::Write => Work::Write(self.bytes.get(tx.at..tx.len).ok_or(Error::Phase)?),
                    Phase::Flush => Work::Flush,
                    Phase::WaitIdle => Work::WaitIdle,
                }
            }
        })
    }

    /// Acknowledges `count` bytes copied from the offered suffix at monotonic `now`
    /// in milliseconds. Returns success, entering Flush when all bytes are copied.
    /// Wrong phase preserves progress; zero/excess count, reversal or expiry quarantines.
    ///
    /// # Errors
    /// Rejects the wrong phase. Zero or excess progress, time reversal and expiry quarantine the pump.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.wrote(1, 1), Ok(()), "one accepted");
    /// assert_eq!(pump.wrote(0, 2), Err(Error::WriteCount), "no progress");
    /// ```
    #[inline]
    pub fn wrote(
        &mut self,
        count: usize,
        now: u64,
    ) -> Result<(), Error> {
        self.check(now)?;
        let Some(tx) = self.transfer.as_mut() else {
            return Err(Error::Phase);
        };
        if !matches!(tx.phase, Phase::Write) {
            return Err(Error::Phase);
        }
        let Some(next) = tx.at.checked_add(count).filter(|&end| count != 0 && end <= tx.len) else {
            return self.fail(Error::WriteCount);
        };
        tx.at = next;
        if tx.at == tx.len {
            tx.phase = Phase::Flush;
        }
        Ok(())
    }

    /// Records software-ring flush at monotonic `now` in milliseconds. Returns success
    /// entering `WaitIdle`, or a phase/clock/deadline error; this is not hardware completion.
    ///
    /// # Errors
    /// Rejects the wrong phase or quarantine. Reversed time or expiry forces quarantine.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.flushed(0), Err(Error::Phase), "still writing");
    /// assert_eq!(pump.wrote(2, 1), Ok(()), "all queued");
    /// assert_eq!(pump.flushed(2), Ok(()), "software ring drained");
    /// ```
    #[inline]
    pub fn flushed(
        &mut self,
        now: u64,
    ) -> Result<(), Error> {
        self.check(now)?;
        let Some(tx) = self.transfer.as_mut() else {
            return Err(Error::Phase);
        };
        if !matches!(tx.phase, Phase::Flush) {
            return Err(Error::Phase);
        }
        tx.phase = Phase::WaitIdle;
        Ok(())
    }

    /// The owner calls only after observing hardware BUSY == false. The pump
    /// cannot itself observe or prove electrical transmission or a CAN ACK.
    /// `now` is monotonic milliseconds. Returns Sent with the original token or Aborted,
    /// clearing the transfer, only from `WaitIdle` within deadline; otherwise returns an error.
    ///
    /// # Errors
    /// Rejects premature completion, quarantine, reversed time or transfer expiry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Completion, Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.wire_idle(0), Err(Error::Phase), "not flushed");
    /// assert_eq!(pump.wrote(2, 1), Ok(()), "all queued");
    /// assert_eq!(pump.flushed(2), Ok(()), "software ring drained");
    /// assert_eq!(pump.wire_idle(3), Ok(Completion::Sent(1)), "hardware idle");
    /// ```
    #[inline]
    pub fn wire_idle(
        &mut self,
        now: u64,
    ) -> Result<Completion<T>, Error> {
        self.check(now)?;
        let Some(tx) = self.transfer.take_if(|entry| matches!(entry.phase, Phase::WaitIdle)) else {
            return Err(Error::Phase);
        };
        Ok(tx.token.map_or(Completion::Aborted, Completion::Sent))
    }

    /// Cancel only bytes not yet copied. Preserve the original deadline while
    /// draining queued bytes; repeated aborts cannot prolong a stalled write.
    /// `now` is monotonic milliseconds. Returns success after removing the completion
    /// token and moving Write to Flush (idle is harmless), or a clock/deadline/quarantine error.
    ///
    /// # Errors
    /// Rejects an already quarantined pump. Reversed time or expiry also forces quarantine.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::serial_tx::{Error, Pump};
    /// let mut pump = Pump::<u8>::new();
    /// assert_eq!(pump.start(1, b"AB", 0), Ok(()), "two bytes queued");
    /// assert_eq!(pump.abort(70), Ok(()), "begin drain");
    /// assert_eq!(
    ///     pump.abort(101),
    ///     Err(Error::Timeout),
    ///     "abort cannot extend a deadline"
    /// );
    /// ```
    #[inline]
    pub fn abort(
        &mut self,
        now: u64,
    ) -> Result<(), Error> {
        self.check(now)?;
        if let Some(tx) = self.transfer.as_mut() {
            tx.token = None;
            if matches!(tx.phase, Phase::Write) {
                tx.phase = Phase::Flush;
            }
        }
        Ok(())
    }
}

impl<T> fmt::Debug for Pump<T> {
    /// Show whether a write is pending or quarantined without borrowing queued bytes.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Pump")
            .field("transfer_is_some", &self.transfer.is_some())
            .field("last_ms", &self.last_ms)
            .field("quarantined", &self.quarantined)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Partial transmit ownership at the absolute deadline.
mod tests {
    use super::*;
    /// A one-byte prefix cannot extend a two-byte transfer even if abort begins at expiry.
    ///
    /// # Panics
    /// Fails if drain moves the deadline or releases the original completion token.
    #[test]
    fn partial_abort_keeps_original_deadline() {
        let mut pump = Pump::new();
        assert_eq!(pump.start(1_u8, b"AT", 10), Ok(()));
        assert_eq!(pump.wrote(1, 11), Ok(()));
        assert_eq!(pump.abort(110), Ok(()));
        assert_eq!(pump.work(110), Ok(Work::Flush));
        assert_eq!(pump.flushed(111), Err(Error::Timeout));
        assert_eq!(pump.wire_idle(112), Err(Error::Quarantined));
    }
}
