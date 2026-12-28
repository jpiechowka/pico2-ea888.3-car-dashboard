//! Bounded handshake for a preprovisioned, externally qualified Longan firmware.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
//! let mut boot = Bootstrap::new(0);
//! assert_eq!(boot.poll(49), Ok(None), "quiet guard");
//! assert_eq!(
//!     boot.poll(50)
//!         .map(|pending| pending.map(|command| command.bytes)),
//!     Ok(Some(b"+++".as_slice())),
//!     "enter command"
//! );
//! assert_eq!(
//!     boot.poll(151),
//!     Err(Error::TxTimeout),
//!     "no transmit completion"
//! );
//! ```
//! Never writes EEPROM or discovers baud. Quiet time only guards host commands;
//! only the complete requested data-mode banner establishes an RX12 boundary.

/// Required UART receive silence in milliseconds before issuing +++; not framing evidence.
pub const QUIET_MS: u64 = 50;
/// Inclusive total quiet-acquisition budget in milliseconds, unaffected by incoming bytes.
pub const QUIET_TOTAL_MS: u64 = 1_000;
/// Inclusive command UART-completion allowance in milliseconds from issue.
pub const TX_MS: u64 = 100;
/// Inclusive reply allowance in milliseconds from command issue, not TX completion.
pub const REPLY_MS: u64 = 500;

/// Handshake failure; Clock and Exhausted are permanently terminal for this instance.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
/// let mut boot = Bootstrap::new(0);
/// assert_eq!(
///     boot.poll(1_001),
///     Err(Error::QuietTimeout),
///     "quiet acquisition expired"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Monotonic time regressed.
    Clock,
    /// Command identity cannot advance without reuse.
    Exhausted,
    /// Completion token is wrong, duplicate or no longer awaited; state is preserved.
    StaleTx,
    /// Quiet acquisition exceeded `QUIET_TOTAL_MS`.
    QuietTimeout,
    /// UART command completion exceeded `TX_MS`.
    TxTimeout,
    /// Expected reply did not complete within `REPLY_MS` from command issue.
    ReplyTimeout,
    /// Byte differs from the exact expected reply or arrived in an invalid phase.
    UnexpectedReply,
    /// Owner observed missing/untrustworthy receive bytes and invalidated the handshake.
    ReceiveLoss,
}

/// Coarse handshake state; Online proves only the externally qualified banner boundary.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Status};
/// let boot = Bootstrap::new(0);
/// assert_eq!(boot.status(), Status::Quiet, "no boundary yet");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for a bounded quiet interval before +++.
    Quiet,
    /// Issuing or matching the enter/probe/quit exchange.
    Handshake,
    /// Complete requested data-mode banner and all TX completions observed.
    Online,
    /// No further work until an allowed external discard/restart.
    Fault(
        /// Latched cause, with Clock/Exhausted protected from replacement.
        Error,
    ),
}
/// Incremental handshake result; only Boundary permits subsequent bytes to enter RX12.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Event};
/// let mut boot = Bootstrap::new(1);
/// assert_eq!(
///     boot.receive(0, 2),
///     Ok(Event::None),
///     "quiet-phase noise is not a boundary"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// No completed data-mode boundary yet.
    None,
    /// Exact final banner and UART completion jointly established the new byte boundary.
    Boundary,
}
/// Unforgeable, monotonically issued command completion identity.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error, Event, Token};
/// let mut boot = Bootstrap::new(0);
/// let pending = boot.poll(50);
/// assert!(matches!(pending, Ok(Some(_))), "enter issued");
/// if let Ok(Some(command)) = pending {
///     let token: Token = command.token;
///     assert_eq!(
///         boot.tx_completed(token, 51),
///         Ok(Event::None),
///         "reply still needed"
///     );
///     assert_eq!(
///         boot.tx_completed(token, 52),
///         Err(Error::StaleTx),
///         "single completion"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token(
    /// Nonzero serial, never reused across restart.
    u64,
);
/// One static handshake command and the identity required at UART completion.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Command};
/// let mut boot = Bootstrap::new(0);
/// let pending = boot.poll(50);
/// assert!(
///     matches!(
///         pending,
///         Ok(Some(Command {
///             bytes: b"+++",
///             token: _
///         }))
///     ),
///     "exact enter bytes"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    /// Unique completion ticket for this command.
    pub token: Token,
    /// Exact command bytes, including CRLF where applicable.
    pub bytes: &'static [u8],
}
/// Fixed, non-provisioning handshake order.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// Escape from data mode with +++.
    Enter,
    /// Verify command response with AT.
    Probe,
    /// Return to data mode with AT+Q.
    Quit,
}
impl Step {
    /// Returns the exact static command bytes for this step; no EEPROM-setting command is included.
    ///
    /// Exactly three command strings are queued in handshake order. See
    /// [`offline_handshake_admits_only_raw_records_before_parking`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/service.rs).
    const fn command(self) -> &'static [u8] {
        match self {
            Self::Enter => b"+++",
            Self::Probe => b"AT\r\n",
            Self::Quit => b"AT+Q\r\n",
        }
    }

    /// Returns the complete expected reply, including line endings and final data-mode banner.
    ///
    /// The final OK and data-mode lines establish the boundary. See
    /// [`offline_handshake_admits_only_raw_records_before_parking`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/service.rs).
    const fn reply(self) -> &'static [u8] {
        match self {
            Self::Enter => b"ENTER INTO SETTING MODE\r\n",
            Self::Probe => b"OK\r\n",
            Self::Quit => b"OK\r\nENTER DATA MODE\r\n",
        }
    }
}
/// Detailed handshake state with one outstanding command and bounded byte matching.
#[derive(Clone, Copy, Debug)]
enum Phase {
    /// Initial/recovery guard interval, not evidence of frame alignment.
    Quiet {
        /// Monotonic milliseconds when this quiet attempt began.
        started: u64,
        /// Monotonic milliseconds of the last received byte, initially started.
        last_rx: u64,
    },
    /// Next poll may issue exactly one command.
    Issue(
        /// Next fixed handshake step.
        Step,
    ),
    /// Command issued; reply bytes and TX completion may arrive in either order.
    Wait {
        /// Command/reply pair being matched.
        step: Step,
        /// Exact pending UART completion identity.
        token: Token,
        /// Issue time in milliseconds, shared by TX and reply deadlines.
        started: u64,
        /// Hardware-idle completion accepted for this command.
        sent: bool,
        /// Matching prefix length of the exact expected reply.
        matched: usize,
    },
    /// Final boundary established; raw bytes must now be routed elsewhere.
    Online,
    /// Handshake closed until external recovery, except terminal errors never recover.
    Fault(
        /// Protected terminal or recoverable failure cause.
        Error,
    ),
}
/// Forking the handshake could duplicate a command or reuse a serial ticket.
impl !Copy for Bootstrap {}

/// Bounded banner matcher; the owner supplies clock, I/O completion and recovery guarantees.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::bootstrap::Bootstrap;
/// let mut boot = Bootstrap::new(10);
/// assert_eq!(
///     boot.poll(59),
///     Ok(None),
///     "quiet period starts at construction"
/// );
/// ```
#[derive(Debug)]
pub struct Bootstrap {
    /// Current quiet/command/reply/terminal state.
    phase: Phase,
    /// Last command ticket issued; retained across recovery.
    serial: u64,
    /// Last monotonic time observation in milliseconds.
    last_ms: u64,
}
impl Bootstrap {
    /// Returns a quiet-phase handshake starting at monotonic `now` in milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Status};
    /// let boot = Bootstrap::new(20);
    /// assert_eq!(boot.status(), Status::Quiet, "wait before transmitting");
    /// ```
    #[must_use = "Retain the handshake phase and command identities."]
    #[inline]
    pub const fn new(now: u64) -> Self {
        Self {
            phase: Phase::Quiet {
                started: now,
                last_rx: now,
            },
            serial: 0,
            last_ms: now,
        }
    }

    /// Returns coarse phase and latched fault without advancing time or issuing commands.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Status};
    /// let mut boot = Bootstrap::new(0);
    /// assert!(matches!(boot.poll(50), Ok(Some(_))), "pending transmit");
    /// assert_eq!(boot.status(), Status::Handshake, "not yet online");
    /// ```
    #[must_use = "Check for a qualified boundary before accepting records."]
    #[inline]
    pub const fn status(&self) -> Status {
        match self.phase {
            Phase::Quiet { started: _, last_rx: _ } => Status::Quiet,
            Phase::Issue(_)
            | Phase::Wait {
                step: _,
                token: _,
                started: _,
                sent: _,
                matched: _,
            } => Status::Handshake,
            Phase::Online => Status::Online,
            Phase::Fault(error) => Status::Fault(error),
        }
    }

    /// Latches `error`, preserving an already terminal Clock/Exhausted cause.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
    /// let mut boot = Bootstrap::new(0);
    /// boot.fault(Error::ReceiveLoss);
    /// assert_eq!(
    ///     boot.poll(1),
    ///     Err(Error::ReceiveLoss),
    ///     "loss closes the attempt"
    /// );
    /// ```
    #[inline]
    pub const fn fault(
        &mut self,
        error: Error,
    ) {
        // Exhausted identities and a regressed clock must never be resurrected.
        if !matches!(self.phase, Phase::Fault(Error::Clock | Error::Exhausted)) {
            self.phase = Phase::Fault(error);
        }
    }

    /// Latches `error` subject to terminal-cause protection and returns Err(error).
    ///
    /// Exhausting the serial permanently closes the attempt. See
    /// [`exhausted_command_identity_stays_closed_across_fault_and_restart`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/bootstrap.rs).
    ///
    /// # Errors
    /// Returns the supplied failure after closing the current attempt.
    const fn fail<T>(
        &mut self,
        error: Error,
    ) -> Result<T, Error> {
        self.fault(error);
        Err(error)
    }

    /// Checks monotonic `now` in milliseconds and inclusive phase deadlines. Returns
    /// success while admissible or latches/reports a clock/deadline error; existing faults persist.
    ///
    /// The initial 50 ms quiet period permits the enter command. See
    /// [`offline_handshake_admits_only_raw_records_before_parking`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/service.rs).
    ///
    /// # Errors
    /// Rejects clock reversal, a latched failure or expiry of a quiet, transmit or reply budget.
    const fn check(
        &mut self,
        now: u64,
    ) -> Result<(), Error> {
        if now < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now;
        match self.phase {
            Phase::Fault(error) => Err(error),
            Phase::Quiet { started, last_rx: _ } if now.saturating_sub(started) > QUIET_TOTAL_MS => {
                self.fail(Error::QuietTimeout)
            }
            Phase::Wait {
                started,
                sent: false,
                step: _,
                token: _,
                matched: _,
            } if now.saturating_sub(started) > TX_MS => self.fail(Error::TxTimeout),
            Phase::Wait {
                started,
                step: _,
                token: _,
                sent: _,
                matched: _,
            } if now.saturating_sub(started) > REPLY_MS => self.fail(Error::ReplyTimeout),
            Phase::Quiet { started: _, last_rx: _ }
            | Phase::Issue(_)
            | Phase::Wait {
                step: _,
                token: _,
                started: _,
                sent: _,
                matched: _,
            }
            | Phase::Online => Ok(()),
        }
    }

    /// The owner must already have invalidated its transaction/record parser,
    /// drained software TX and BUSY, and successfully discarded local RX.
    /// `now` is monotonic milliseconds. Returns success after restarting the quiet
    /// guard without resetting ticket serials; Clock/Exhausted remain closed, and reversal latches Clock.
    ///
    /// # Errors
    /// Clock regression and identity exhaustion remain terminal across restarts.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
    /// let mut boot = Bootstrap::new(0);
    /// boot.fault(Error::ReceiveLoss);
    /// assert_eq!(boot.restart_after_discard(4), Ok(()), "discard complete");
    /// assert_eq!(
    ///     boot.restart_after_discard(3),
    ///     Err(Error::Clock),
    ///     "clock reversed"
    /// );
    /// ```
    #[inline]
    pub const fn restart_after_discard(
        &mut self,
        now: u64,
    ) -> Result<(), Error> {
        if let Phase::Fault(error @ (Error::Clock | Error::Exhausted)) = self.phase {
            return Err(error);
        }
        if now < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now;
        self.phase = Phase::Quiet {
            started: now,
            last_rx: now,
        };
        Ok(())
    }

    /// Advances quiet/issue work at monotonic `now` in milliseconds. Returns at most
    /// one new command, None while awaiting progress/online, or a latched deadline/
    /// clock/exhaustion error. Repeated polls never issue the same ticket twice.
    ///
    /// # Errors
    /// Rejects exhausted tokens, reversed time, expired deadlines and existing faults.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
    /// let mut boot = Bootstrap::new(0);
    /// assert_eq!(boot.poll(49), Ok(None), "guard not elapsed");
    /// assert_eq!(
    ///     boot.poll(48),
    ///     Err(Error::Clock),
    ///     "reversal closes the handshake"
    /// );
    /// ```
    #[inline]
    pub fn poll(
        &mut self,
        now: u64,
    ) -> Result<Option<Command>, Error> {
        self.check(now)?;
        if matches!(self.phase, Phase::Quiet{ last_rx, started:_} if now.saturating_sub(last_rx) >= QUIET_MS) {
            self.phase = Phase::Issue(Step::Enter);
        }
        let Phase::Issue(step) = self.phase else {
            return Ok(None);
        };
        let Some(serial) = self.serial.checked_add(1) else {
            return self.fail(Error::Exhausted);
        };
        self.serial = serial;
        let token = Token(serial);
        self.phase = Phase::Wait {
            step,
            token,
            started: now,
            sent: false,
            matched: 0,
        };
        Ok(Some(Command {
            token,
            bytes: step.command(),
        }))
    }

    /// Advances only when both full reply and UART completion exist. Returns Boundary
    /// for final Quit completion, otherwise None; no command is issued here.
    ///
    /// The complete handshake ends in raw observation mode. See
    /// [`offline_handshake_admits_only_raw_records_before_parking`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/service.rs).
    const fn advance(&mut self) -> Event {
        if let Phase::Wait {
            step,
            sent: true,
            matched,
            token: _,
            started: _,
        } = self.phase
            && matched == step.reply().len()
        {
            self.phase = match step {
                Step::Enter => Phase::Issue(Step::Probe),
                Step::Probe => Phase::Issue(Step::Quit),
                Step::Quit => Phase::Online,
            };
            if matches!(self.phase, Phase::Online) {
                return Event::Boundary;
            }
        }
        Event::None
    }

    /// Completion includes UARTFR.BUSY clearing, not just software-ring flush.
    /// `token` must be the exact uncompleted command ticket; `now` is monotonic
    /// milliseconds. Returns the next event after deadline checks, or `StaleTx` before
    /// changing time/state for duplicate/foreign completions.
    ///
    /// # Errors
    /// Rejects stale completions before advancing time. Other failures follow the active deadline.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error, Event};
    /// let mut boot = Bootstrap::new(0);
    /// let pending = boot.poll(50);
    /// assert!(matches!(pending, Ok(Some(_))), "enter issued");
    /// if let Ok(Some(command)) = pending {
    ///     assert_eq!(
    ///         boot.tx_completed(command.token, 150),
    ///         Ok(Event::None),
    ///         "inclusive deadline"
    ///     );
    ///     assert_eq!(
    ///         boot.tx_completed(command.token, 151),
    ///         Err(Error::StaleTx),
    ///         "duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn tx_completed(
        &mut self,
        token: Token,
        now: u64,
    ) -> Result<Event, Error> {
        if !matches!(self.phase, Phase::Wait{ token: expected, sent: false, step:_,started:_,matched:_} if token == expected)
        {
            return Err(Error::StaleTx);
        }
        self.check(now)?;
        if let Phase::Wait {
            step,
            token: current,
            started,
            matched,
            sent: _,
        } = self.phase
        {
            self.phase = Phase::Wait {
                step,
                token: current,
                started,
                matched,
                sent: true,
            };
        }
        Ok(self.advance())
    }

    /// Call byte-by-byte; on Boundary, route every following byte to RX12.
    /// The runtime drains TX first, retaining early replies in its IRQ buffer.
    /// `byte` is the next ordered UART byte and `now` monotonic milliseconds. Returns
    /// Boundary only after the complete final reply plus TX completion; quiet bytes
    /// restart the silence guard, while any unexpected handshake byte latches failure.
    ///
    /// # Errors
    /// Rejects unexpected bytes, deadline violations, clock reversal or an existing fault.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::bootstrap::{Bootstrap, Error};
    /// let mut boot = Bootstrap::new(0);
    /// assert!(matches!(boot.poll(50), Ok(Some(_))), "enter issued");
    /// assert_eq!(
    ///     boot.receive(b'X', 51),
    ///     Err(Error::UnexpectedReply),
    ///     "first byte must be E"
    /// );
    /// ```
    #[inline]
    pub fn receive(
        &mut self,
        byte: u8,
        now: u64,
    ) -> Result<Event, Error> {
        self.check(now)?;
        match self.phase {
            Phase::Quiet { started, last_rx: _ } => self.phase = Phase::Quiet { started, last_rx: now },
            Phase::Wait {
                step,
                token,
                started,
                sent,
                matched,
            } if step.reply().get(matched) == Some(&byte) => {
                self.phase = Phase::Wait {
                    step,
                    token,
                    started,
                    sent,
                    matched: matched.strict_add(1),
                }
            }
            Phase::Wait {
                step: _,
                token: _,
                started: _,
                sent: _,
                matched: _,
            }
            | Phase::Issue(_)
            | Phase::Online
            | Phase::Fault(_) => return self.fail(Error::UnexpectedReply),
        }
        Ok(self.advance())
    }
}

#[cfg(test)]
/// Terminal handshake identity regression tests.
mod tests {
    use super::*;

    /// Verifies exhausted ticket identity survives replacement faults and attempted restart.
    ///
    /// # Panics
    /// Fails if the exhausted serial can be reset or replaced by receive loss.
    #[test]
    fn exhausted_command_identity_stays_closed_across_fault_and_restart() {
        let mut boot = Bootstrap::new(0);
        boot.serial = u64::MAX;
        assert_eq!(boot.poll(50), Err(Error::Exhausted));
        boot.fault(Error::ReceiveLoss);
        assert_eq!(boot.restart_after_discard(100), Err(Error::Exhausted));
        assert_eq!(boot.status(), Status::Fault(Error::Exhausted));
    }
}
