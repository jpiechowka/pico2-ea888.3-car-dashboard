//! One outstanding read transaction with TX and response deadline ownership.
//!
//! Single-owner read transaction state. TX tickets include request generation
//! and a unique serial, so old or duplicate UART completions cannot authorize RX.
use core::fmt::{self, Debug, Formatter};
use core::ops::ControlFlow::{self, Break, Continue};

use heapless::Vec;

use super::CanFrame;
use super::isotp::{IsoError, IsoTpRx, MAX_PAYLOAD, RxEventRef};
use super::request::{Reply, ReplyError, Request};

/// Initial-response application budget in milliseconds after UART completion; not ECU-qualified.
pub const RESPONSE_MS: u64 = 500;
/// Response allowance in milliseconds after each accepted NRC 0x78, capped by `TOTAL_MS`.
pub const PENDING_MS: u64 = 1_000;
/// Inclusive absolute transaction budget in milliseconds from request admission.
pub const TOTAL_MS: u64 = 5_000;
/// Inclusive UART completion allowance in milliseconds for each request/FC write.
pub const TX_MS: u64 = 100;
/// Maximum accepted NRC 0x78 responses per request; the fourth fails.
pub const MAX_PENDING: u8 = 3;

/// Owner/API failure distinct from a completed transaction's protocol failure event.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, TransactionError};
/// assert!(
///     matches!(Client::new(0x800, 0x7E8, 1), Err(TransactionError::Address)),
///     "extended ID"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionError {
    /// Non-eleven-bit or equal transmit/receive identifiers.
    Address,
    /// Initial epoch zero or replacement epoch not strictly newer.
    Epoch,
    /// Regressed clock or unrepresentable total deadline; reversal invalidates transport.
    Clock,
    /// A request is already active; no new request is admitted.
    Busy,
    /// TX token is absent, duplicate or belongs to older work; no clock/state change.
    StaleTx,
    /// Request-generation or TX-serial counter cannot advance without reuse.
    Exhausted,
    /// Transport is invalidated; a newly qualified epoch is required.
    WireFault,
}
/// Terminal transaction failure reported with the original request.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, Event, Failure};
/// use dashboard_core::diagnostics::request::Request;
/// let request = Request::Obd(5);
/// let expired = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
///     let tx = client.start(request, 0)?;
///     client.tx_completed(tx.token, 101)
/// });
/// assert_eq!(
///     expired,
///     Ok(Event::Failed {
///         request,
///         reason: Failure::TxTimeout
///     }),
///     "late UART"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// A UART write exceeded its completion allowance.
    TxTimeout,
    /// No matching first reply began within the response allowance.
    ResponseTimeout,
    /// Absolute request budget expired, regardless of pending replies.
    TotalTimeout,
    /// More than `MAX_PENDING` response-pending replies arrived.
    PendingLimit,
    /// Response exceeded fixed reassembly storage; overflow FC has completed.
    Oversized,
    /// Reassembly, flow-control or transport-clock failure.
    Transport(
        /// Exact ISO-TP error.
        IsoError,
    ),
    /// Malformed matching application reply.
    Reply(
        /// Exact service/identifier/length classification.
        ReplyError,
    ),
}
/// Unforgeable completion identity unique across requests and transport epochs of this client.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, Event, TransactionError, TxToken};
/// use dashboard_core::diagnostics::request::Request;
/// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
///     let ticket: TxToken = client.start(Request::Obd(5), 0)?.token;
///     Ok((
///         client.tx_completed(ticket, 1)?,
///         client.tx_completed(ticket, 2),
///     ))
/// });
/// assert_eq!(
///     observation,
///     Ok((Event::Ignored, Err(TransactionError::StaleTx))),
///     "a ticket completes once"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxToken {
    /// Owning nonzero request generation, retained across epoch changes.
    generation: u64,
    /// Nonzero serial for this UART write, including flow-control writes.
    serial: u64,
}
/// One CAN record to transmit; owner must report this exact token only after UART idle.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, TxAction};
/// use dashboard_core::diagnostics::request::Request;
/// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
///     let tx: TxAction = client.start(Request::Obd(5), 0)?;
///     Ok((tx.frame.id(), tx.frame.data().len()))
/// });
/// assert_eq!(
///     observation,
///     Ok((0x7E0, 8)),
///     "padded request, not the responder ID"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxAction {
    /// Completion identity invalidated by transaction termination or wire faults.
    pub token: TxToken,
    /// Known-DLC classical CAN frame, not proof of actual CAN delivery.
    pub frame: CanFrame,
}
/// Correlated positive reply with service/identifier headers removed.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, Event, Response, TransactionError};
/// use dashboard_core::diagnostics::request::Request;
/// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
///     let tx = client.start(Request::Obd(5), 0)?;
///     let sent = client.tx_completed(tx.token, 1)?;
///     let frame = dashboard_core::diagnostics::CanFrame::new(0x7E8, &[3, 0x41, 5, 70])
///         .map_err(|_address| TransactionError::Address)?;
///     let reply: Option<Response> = client.receive(&frame, 1, 2)?.break_value();
///     Ok((sent, reply.map(|response| (response.request, response.bytes))))
/// });
/// assert!(matches!(observation, Ok((Event::Ignored, Some((Request::Obd(5), data)))) if data.as_slice() == [70]),
///         "positive response strips the service and PID");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    /// Request whose positive service and identifier matched.
    pub request: Request,
    /// Nonzero request generation suitable for sample ordering.
    pub generation: u64,
    /// Qualified transport-boundary generation supplied by the owner.
    pub epoch: u64,
    /// Exact eleven-bit responder identifier.
    pub ecu: u16,
    /// Monotonic milliseconds at complete reply admission.
    pub received_at_ms: u64,
    /// Application data after positive service and PID/DID, still requiring decoder validation.
    pub bytes: Vec<u8, MAX_PAYLOAD>,
}
/// Progress or a terminal outcome without positive data. [`Client::receive`] returns
/// successful data separately so timeouts and TX completions require no payload storage.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::{Client, Event};
/// use dashboard_core::diagnostics::request::Request;
/// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
///     let tx = client.start(Request::Obd(5), 0)?;
///     client.tx_completed(tx.token, 1)
/// });
/// assert_eq!(
///     observation,
///     Ok(Event::Ignored),
///     "request TX starts receive without returning data"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// No application transition: idle, irrelevant input or accepted TX completion.
    Ignored,
    /// More reassembly data or a later response after NRC 0x78 is required.
    Pending,
    /// Transmit CTS and confirm its token before accepting the next block.
    FlowControl(
        /// Record and unique UART completion token.
        TxAction,
    ),
    /// Transmit overflow FC. Its completion terminates this oversized response.
    Overflow(
        /// Overflow record and unique UART completion token.
        TxAction,
    ),
    /// Terminal matching negative response other than NRC 0x78.
    Negative {
        /// Original request.
        request: Request,
        /// ECU negative-response code, without interpretation as supported/unsupported.
        nrc: u8,
    },
    /// Terminal failure; outstanding UART work also invalidates transport.
    Failed {
        /// Original request.
        request: Request,
        /// Failure that ended this transaction.
        reason: Failure,
    },
}
/// Meaning of the one outstanding UART write.
#[derive(Clone, Copy)]
enum TxKind {
    /// Starts response reception after completion.
    Request,
    /// Permits the next consecutive-frame block after completion.
    FlowControl,
    /// Completes the oversized-response failure after sending overflow FC.
    Overflow,
}
/// One write whose completion has not yet been accepted.
#[derive(Clone, Copy)]
struct PendingTx {
    /// Exact identity required by `tx_completed`.
    token: TxToken,
    /// State transition authorized by successful completion.
    kind: TxKind,
    /// Inclusive absolute UART completion deadline, monotonic milliseconds.
    deadline: u64,
}
/// Correlation and deadline state for one admitted request.
#[derive(Clone, Copy)]
struct Transaction {
    /// Read service and PID/DID to match.
    request: Request,
    /// Unique request sequence, never reset by changing epoch.
    generation: u64,
    /// Inclusive absolute deadline in milliseconds, never extended by NRC 0x78.
    hard_deadline: u64,
    /// Inclusive initial/pending-response deadline in milliseconds.
    response_deadline: u64,
    /// Original request UART completion was accepted.
    sent: bool,
    /// A matching first frame started reassembly; ISO-TP deadlines now govern progress.
    reply_started: bool,
    /// Accepted NRC 0x78 count, bounded by `MAX_PENDING`.
    pending_count: u8,
}

/// Single-owner transaction engine. Caller supplies qualified CAN records and UART
/// completion; no ECU, bridge, timing or physical-delivery qualification is inferred.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::Client;
/// let idle = Client::new(0x7E0, 0x7E8, 1).map(|client| (client.epoch(), client.active()));
/// assert_eq!(idle, Ok((1, false)), "a fresh transport starts idle");
/// ```
pub struct Client {
    /// Eleven-bit request/flow-control CAN identifier.
    tx_id: u16,
    /// Different eleven-bit responder identifier.
    rx_id: u16,
    /// Nonzero owner-issued transport generation.
    epoch: u64,
    /// Last issued request generation; exhaustion never wraps.
    generation: u64,
    /// Last issued UART ticket serial; exhaustion never wraps.
    tx_serial: u64,
    /// Last accepted monotonic millisecond observation.
    last_ms: u64,
    /// Sticky need for an independently qualified newer epoch.
    wire_fault: bool,
    /// Bounded reassembly for the active response.
    rx: IsoTpRx,
    /// Current request or None while idle.
    active: Option<Transaction>,
    /// Sole UART write awaiting exact completion.
    pending_tx: Option<PendingTx>,
}
impl Client {
    /// Returns an idle client bound to distinct eleven-bit `tx_id`/`rx_id` and nonzero
    /// `epoch`, or Address/Epoch without issuing traffic. Initial monotonic clock is zero.
    ///
    /// # Errors
    ///
    /// Rejects identical or extended addresses and a zero generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, TransactionError};
    /// assert!(
    ///     matches!(Client::new(0x7E0, 0x7E8, 0), Err(TransactionError::Epoch)),
    ///     "zero epoch"
    /// );
    /// assert!(
    ///     matches!(Client::new(0x7E8, 0x7E8, 1), Err(TransactionError::Address)),
    ///     "same ID"
    /// );
    /// ```
    #[inline]
    pub const fn new(
        tx_id: u16,
        rx_id: u16,
        epoch: u64,
    ) -> Result<Self, TransactionError> {
        if tx_id > 0x7FF || rx_id > 0x7FF || tx_id == rx_id {
            return Err(TransactionError::Address);
        }
        if epoch == 0 {
            return Err(TransactionError::Epoch);
        }
        Ok(Self {
            tx_id,
            rx_id,
            epoch,
            generation: 0,
            tx_serial: 0,
            last_ms: 0,
            wire_fault: false,
            rx: IsoTpRx::new(),
            active: None,
            pending_tx: None,
        })
    }

    /// Returns whether a request is active, including outstanding UART writes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, Event};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     let sent = client.tx_completed(tx.token, 1)?;
    ///     Ok((sent, client.active()))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((Event::Ignored, true)),
    ///     "TX completion still leaves the reply outstanding"
    /// );
    /// ```
    #[must_use = "an active request blocks the next start"]
    #[inline]
    pub const fn active(&self) -> bool { self.active.is_some() }

    /// Returns the currently admitted transport-boundary generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::Client;
    /// let generation = Client::new(1, 2, 9).map(|client| client.epoch());
    /// assert_eq!(
    ///     generation,
    ///     Ok(9),
    ///     "transport generation is supplied by the caller"
    /// );
    /// ```
    #[must_use = "use this generation to reject stale input"]
    #[inline]
    pub const fn epoch(&self) -> u64 { self.epoch }

    /// Returns the fixed eleven-bit responder identifier.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::Client;
    /// let responder = Client::new(1, 0x7FF, 1).map(|client| client.response_id());
    /// assert_eq!(responder, Ok(0x7FF), "largest standard identifier");
    /// ```
    #[must_use = "only the configured responder can complete a transaction"]
    #[inline]
    pub const fn response_id(&self) -> u16 { self.rx_id }

    /// Returns whether transport ambiguity forbids another request until `change_epoch`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::Client;
    /// let healthy = Client::new(1, 2, 1).map(|client| client.requires_new_epoch());
    /// assert_eq!(
    ///     healthy,
    ///     Ok(false),
    ///     "new client has no outstanding wire fault"
    /// );
    /// ```
    #[must_use = "transport faults require a newly qualified epoch"]
    #[inline]
    pub const fn requires_new_epoch(&self) -> bool { self.wire_fault }

    /// Known byte loss or an abandoned UART write invalidates all local tokens.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, TransactionError};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     client.invalidate_transport();
    ///     Ok((
    ///         client.requires_new_epoch(),
    ///         client.tx_completed(tx.token, 1),
    ///     ))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((true, Err(TransactionError::StaleTx))),
    ///     "pending token revoked"
    /// );
    /// ```
    #[inline]
    pub fn invalidate_transport(&mut self) {
        self.clear();
        self.wire_fault = true;
    }

    /// Clears active request, UART ticket and reassembly without changing clock, counters or wire fault.
    ///
    /// Missing transmit completion retires the outstanding transaction. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/session.rs).
    fn clear(&mut self) {
        self.active = None;
        self.pending_tx = None;
        self.rx.abort();
    }

    /// Admits monotonic `now` in milliseconds. Returns success and updates last time;
    /// reversal clears the transaction, latches wire fault and returns Clock.
    ///
    /// The original request remains eligible at the 100 ms boundary. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/session.rs).
    ///
    /// # Errors
    ///
    /// Regressed time invalidates local transport, including queued TX tokens.
    fn clock(
        &mut self,
        now: u64,
    ) -> Result<(), TransactionError> {
        if now < self.last_ms {
            self.clear();
            self.wire_fault = true;
            return Err(TransactionError::Clock);
        }
        self.last_ms = now;
        Ok(())
    }

    /// Only a newly qualified transport boundary may clear a wire failure.
    /// Keep counters monotonic across epochs, including sample generations.
    /// `epoch` must strictly exceed the current value; `now` is monotonic milliseconds.
    /// Returns success after aborting local work and clearing wire fault, or Epoch without
    /// mutation / Clock with transport invalidation. Caller must first drain/discard old I/O.
    ///
    /// # Errors
    ///
    /// Rejects a non-increasing epoch before checking for clock regression.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, TransactionError};
    /// let replacement = Client::new(1, 2, 1).and_then(|mut client| {
    ///     client.change_epoch(2, 10)?;
    ///     client.change_epoch(2, 11)
    /// });
    /// assert_eq!(
    ///     replacement,
    ///     Err(TransactionError::Epoch),
    ///     "replacement must advance"
    /// );
    /// ```
    #[inline]
    pub fn change_epoch(
        &mut self,
        epoch: u64,
        now: u64,
    ) -> Result<(), TransactionError> {
        if epoch <= self.epoch {
            return Err(TransactionError::Epoch);
        }
        self.clock(now)?;
        self.clear();
        self.epoch = epoch;
        self.wire_fault = false;
        Ok(())
    }

    /// Returns a new UART action for `frame`, owning request `generation`, and `kind`
    /// at checked monotonic `now` in milliseconds. Replaces the pending slot; callers
    /// enforce serialization. Serial exhaustion clears work and latches wire fault.
    ///
    /// A segmented reply receives a dedicated flow-control token. See
    /// [`segmented_publication_survives_receiver_reuse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/client.rs).
    ///
    /// # Errors
    ///
    /// A serial that would wrap invalidates transport and returns exhaustion.
    fn queue(
        &mut self,
        frame: CanFrame,
        generation: u64,
        kind: TxKind,
        now: u64,
    ) -> Result<TxAction, TransactionError> {
        let Some(serial) = self.tx_serial.checked_add(1) else {
            self.clear();
            self.wire_fault = true;
            return Err(TransactionError::Exhausted);
        };
        self.tx_serial = serial;
        let token = TxToken { generation, serial };
        self.pending_tx = Some(PendingTx {
            token,
            kind,
            deadline: now.saturating_add(TX_MS),
        });
        Ok(TxAction { token, frame })
    }

    /// Admits read `request` at monotonic `now` in milliseconds and returns its UART
    /// action. Requires idle, usable transport. Busy/wire-fault checks precede time;
    /// clock reversal invalidates transport, deadline/generation overflow rejects admission,
    /// and UART-serial exhaustion additionally latches wire fault. No I/O is performed.
    ///
    /// # Errors
    ///
    /// Rejects a faulted or busy client, clock reversal, deadline overflow, invalid addressing
    /// or exhausted request and TX identities.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, TransactionError};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     Ok((tx.frame.id(), client.start(Request::Obd(6), 1)))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((0x7E0, Err(TransactionError::Busy))),
    ///     "only one active read"
    /// );
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        request: Request,
        now: u64,
    ) -> Result<TxAction, TransactionError> {
        if self.wire_fault {
            return Err(TransactionError::WireFault);
        }
        if self.active() {
            return Err(TransactionError::Busy);
        }
        self.clock(now)?;
        let hard_deadline = now.checked_add(TOTAL_MS).ok_or(TransactionError::Clock)?;
        let generation = self.generation.checked_add(1).ok_or(TransactionError::Exhausted)?;
        let frame = request
            .frame(self.tx_id)
            .map_err(|_address| TransactionError::Address)?;
        let tx = self.queue(frame, generation, TxKind::Request, now)?;
        self.generation = generation;
        self.active = Some(Transaction {
            request,
            generation,
            hard_deadline,
            response_deadline: hard_deadline,
            sent: false,
            reply_started: false,
            pending_count: 0,
        });
        Ok(tx)
    }

    /// Returns the failure event for active `request` with `reason`. Outstanding UART work latches a wire fault.
    ///
    /// A timed-out pending transmission latches a wire failure. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/session.rs).
    fn fail(
        &mut self,
        request: Request,
        reason: Failure,
    ) -> Event {
        // Queued UART bytes may still be transmitting. Only a fresh qualified
        // boundary may allow another record after abandoning their completion.
        self.wire_fault |= self.pending_tx.is_some();
        self.clear();
        Event::Failed { request, reason }
    }

    /// Checks monotonic `now` in milliseconds. Returns Ignored or a terminal failure;
    /// deadlines are inclusive, checked UART then total then first-response then ISO-TP.
    /// Clock reversal returns `TransactionError` and invalidates transport even while idle.
    ///
    /// # Errors
    ///
    /// Clock reversal aborts local work and requires a newly qualified epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, Event, Failure};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     let sent = client.tx_completed(tx.token, 1)?;
    ///     Ok((sent, client.tick(501)?, client.tick(502)?))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((
    ///         Event::Ignored,
    ///         Event::Ignored,
    ///         Event::Failed {
    ///             request: Request::Obd(5),
    ///             reason: Failure::ResponseTimeout,
    ///         }
    ///     )),
    ///     "inclusive first-response deadline"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now: u64,
    ) -> Result<Event, TransactionError> {
        self.clock(now)?;
        let Some(active) = self.active else {
            return Ok(Event::Ignored);
        };
        if self.pending_tx.is_some_and(|tx| now > tx.deadline) {
            return Ok(self.fail(active.request, Failure::TxTimeout));
        }
        if now > active.hard_deadline {
            return Ok(self.fail(active.request, Failure::TotalTimeout));
        }
        if active.sent && !active.reply_started && now > active.response_deadline {
            return Ok(self.fail(active.request, Failure::ResponseTimeout));
        }
        if let Err(error) = self.rx.poll_timeout(now) {
            return Ok(self.fail(active.request, Failure::Transport(error)));
        }
        Ok(Event::Ignored)
    }

    /// Serializes the only outstanding UART write. Call after BUSY is clear;
    /// it does not assert CAN acknowledgement or physical `L_Data.confirm`.
    /// `token` must exactly match the outstanding ticket; `now` is monotonic milliseconds.
    /// Returns `StaleTx` before touching clock/state for old/duplicate tokens, otherwise
    /// checks deadlines and returns the resulting progress/failure event. Request completion
    /// starts response reception; CTS completion opens a block; overflow completion fails oversized.
    ///
    /// # Errors
    ///
    /// Stale tickets leave state untouched. A backwards clock or a ticket without
    /// a transaction invalidates local transport.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, Event, TransactionError};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     Ok((
    ///         client.tx_completed(tx.token, 1)?,
    ///         client.tx_completed(tx.token, 0),
    ///     ))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((Event::Ignored, Err(TransactionError::StaleTx))),
    ///     "old ticket before clock"
    /// );
    /// ```
    #[inline]
    pub fn tx_completed(
        &mut self,
        token: TxToken,
        now: u64,
    ) -> Result<Event, TransactionError> {
        let Some(tx) = self.pending_tx.filter(|tx| tx.token == token) else {
            return Err(TransactionError::StaleTx);
        };
        let event = self.tick(now)?;
        if event != Event::Ignored {
            return Ok(event);
        }
        self.pending_tx = None;
        let Some(active) = self.active.as_mut() else {
            self.invalidate_transport();
            return Err(TransactionError::WireFault);
        };
        let request = active.request;
        match tx.kind {
            TxKind::Request => {
                active.sent = true;
                active.response_deadline = now.saturating_add(RESPONSE_MS).min(active.hard_deadline);
                if let Err(error) = self.rx.begin(self.rx_id, self.epoch, now, active.hard_deadline) {
                    return Ok(self.fail(request, Failure::Transport(error)));
                }
            }
            TxKind::FlowControl => {
                if let Err(error) = self.rx.flow_control_sent(now) {
                    return Ok(self.fail(request, Failure::Transport(error)));
                }
            }
            TxKind::Overflow => return Ok(self.fail(request, Failure::Oversized)),
        }
        Ok(Event::Ignored)
    }

    /// Restarts first-response reassembly at checked `now` in milliseconds, retaining
    /// the absolute deadline in `active`. Returns transport admission status.
    ///
    /// A pending NRC before a matching reply preserves the original send timestamp. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/session.rs).
    ///
    /// # Errors
    ///
    /// A rejected responder or deadline leaves the receiver idle.
    fn restart_response(
        &mut self,
        mut active: Transaction,
        now: u64,
    ) -> Result<(), IsoError> {
        self.rx.abort();
        active.reply_started = false;
        self.active = Some(active);
        self.rx.begin(self.rx_id, self.epoch, now, active.hard_deadline)
    }

    /// Returns a queued control action containing `bytes` for the current transaction at
    /// `now` milliseconds. `kind` distinguishes CTS from overflow on TX completion.
    ///
    /// A ten-byte first frame produces block size 4 and separation 5. See
    /// [`segmented_publication_survives_receiver_reuse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/client.rs).
    ///
    /// # Errors
    ///
    /// An absent transaction, invalid CAN address or exhausted serial invalidates transport.
    fn queue_control(
        &mut self,
        bytes: [u8; 8],
        kind: TxKind,
        now: u64,
    ) -> Result<TxAction, TransactionError> {
        let Some(active) = self.active.as_mut() else {
            self.invalidate_transport();
            return Err(TransactionError::WireFault);
        };
        let Ok(control) = CanFrame::new(self.tx_id, &bytes) else {
            self.invalidate_transport();
            return Err(TransactionError::Address);
        };
        active.reply_started = true;
        let generation = active.generation;
        self.queue(control, generation, kind, now)
    }

    /// Processes qualified `frame` from `epoch` at monotonic `now` in milliseconds.
    /// Returns progress, FC transmission or terminal reply/failure after deadline checking.
    /// Wrong responder/epoch and provably foreign service/identifier prefixes are ignored
    /// without renewing deadlines; malformed matching data fails. At most three NRC 0x78
    /// replies extend the response window, never the total budget. Client errors report
    /// clock/identity exhaustion; pending UART ambiguity requires a new qualified epoch.
    /// `Break` transfers an owned positive response. `Continue` reports a control event,
    /// including terminal negative and failed outcomes. Only an active client awaits more work.
    ///
    /// # Errors
    ///
    /// A backwards clock, invalid control address or exhausted TX serial invalidates transport.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::{Client, Event, TransactionError};
    /// use dashboard_core::diagnostics::request::Request;
    /// let observation = Client::new(0x7E0, 0x7E8, 1).and_then(|mut client| {
    ///     let tx = client.start(Request::Obd(5), 0)?;
    ///     let sent = client.tx_completed(tx.token, 1)?;
    ///     let frame = dashboard_core::diagnostics::CanFrame::new(0x7E8, &[3, 0x41, 5, 70])
    ///         .map_err(|_address| TransactionError::Address)?;
    ///     let foreign = client.receive(&frame, 2, 2)?;
    ///     let data = client.receive(&frame, 1, 3)?.break_value();
    ///     Ok((sent, foreign, data.map(|reply| reply.received_at_ms)))
    /// });
    /// assert_eq!(
    ///     observation,
    ///     Ok((
    ///         Event::Ignored,
    ///         core::ops::ControlFlow::Continue(Event::Ignored),
    ///         Some(3)
    ///     )),
    ///     "a wrong epoch cannot complete the request"
    /// );
    /// ```
    #[inline]
    pub fn receive(
        &mut self,
        frame: &CanFrame,
        epoch: u64,
        now: u64,
    ) -> Result<ControlFlow<Response, Event>, TransactionError> {
        let event = self.tick(now)?;
        if event != Event::Ignored {
            return Ok(Continue(event));
        }
        let Some(mut active) = self.active else {
            return Ok(Continue(Event::Ignored));
        };
        if !active.sent || frame.id() != self.rx_id || epoch != self.epoch {
            return Ok(Continue(Event::Ignored));
        }
        let data = frame.data();
        // Proven foreign SF/FF replies must not affect an active reassembly,
        // its pending FC ticket, or any deadline. Invalid framing still reaches
        // the transport's fail-closed checks below.
        let candidate = match data.first().copied() {
            Some(length @ 1..=7) => data.get(1..=usize::from(length)),
            Some(0x10..=0x1F) if data.len() == 8 => data.get(2..),
            _ => None,
        };
        if let Some(prefix) = candidate {
            match active.request.reply(prefix) {
                Err(ReplyError::Service | ReplyError::Identifier) => return Ok(Continue(Event::Ignored)),
                Err(error) => return Ok(Continue(self.fail(active.request, Failure::Reply(error)))),
                _ => {}
            }
        }
        match self.rx.on_frame_ref(frame, epoch, now) {
            Err(error) => Ok(Continue(self.fail(active.request, Failure::Transport(error)))),
            Ok(RxEventRef::Ignored) => Ok(Continue(Event::Ignored)),
            Ok(RxEventRef::Pending) => Ok(Continue(Event::Pending)),
            Ok(RxEventRef::FlowControl(bytes)) => {
                self.queue_control(bytes, TxKind::FlowControl, now)
                    .map(|tx| Continue(Event::FlowControl(tx)))
            }
            Ok(RxEventRef::Overflow(bytes)) => {
                self.queue_control(bytes, TxKind::Overflow, now)
                    .map(|tx| Continue(Event::Overflow(tx)))
            }
            Ok(RxEventRef::Complete(payload)) => {
                match active.request.reply(payload) {
                    Err(ReplyError::Service | ReplyError::Identifier) => {
                        if let Err(error) = self.restart_response(active, now) {
                            return Ok(Continue(self.fail(active.request, Failure::Transport(error))));
                        }
                        Ok(Continue(Event::Ignored))
                    }
                    Err(error) => Ok(Continue(self.fail(active.request, Failure::Reply(error)))),
                    Ok(Reply::Pending) => {
                        if active.pending_count >= MAX_PENDING {
                            return Ok(Continue(self.fail(active.request, Failure::PendingLimit)));
                        }
                        active.pending_count = active.pending_count.saturating_add(1);
                        active.response_deadline = now.saturating_add(PENDING_MS).min(active.hard_deadline);
                        if let Err(error) = self.restart_response(active, now) {
                            return Ok(Continue(self.fail(active.request, Failure::Transport(error))));
                        }
                        Ok(Continue(Event::Pending))
                    }
                    Ok(Reply::Negative(&[_, _, nrc])) => {
                        self.clear();
                        Ok(Continue(Event::Negative {
                            request: active.request,
                            nrc,
                        }))
                    }
                    Ok(Reply::Positive(data_bytes)) => {
                        let Ok(bytes) = Vec::from_slice(data_bytes) else {
                            return Ok(Continue(
                                self.fail(active.request, Failure::Transport(IsoError::Length)),
                            ));
                        };
                        let response = Response {
                            request: active.request,
                            generation: active.generation,
                            epoch: self.epoch,
                            ecu: self.rx_id,
                            received_at_ms: now,
                            bytes,
                        };
                        self.clear();
                        Ok(Break(response))
                    }
                }
            }
        }
    }
}

impl Debug for Client {
    /// Show active request generation and transport health without exposing data.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Client")
            .field("generation", &self.generation)
            .field("wire_fault", &self.wire_fault)
            .field("active_is_some", &self.active.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Synthetic CAN records pin the ownership handoff across two consecutive requests.
mod tests {
    use super::*;

    /// Drives a segmented DID followed by a negative OBD reply, keeping the DID
    /// alive until after the second transaction has reused and cleared the receiver.
    ///
    /// A later negative reply cannot alter the first owned payload. See
    /// [`segmented_publication_survives_receiver_reuse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/client.rs).
    ///
    /// # Errors
    ///
    /// Returns the failed handoff or data invariant if any event or token differs.
    fn retain_segmented_reply() -> Result<(), &'static str> {
        let mut client = Client::new(0x7E0, 0x7E8, 1).map_err(|_error| "client admission")?;
        let start = Request::ReadDid(0xF190);
        let tx = client.start(start, 0).map_err(|_error| "DID admission")?;
        if client.tx_completed(tx.token, 1) != Ok(Event::Ignored) {
            return Err("DID request completion");
        }
        let first =
            CanFrame::new(0x7E8, &[0x10, 10, 0x62, 0xF1, 0x90, 1, 2, 3]).map_err(|_error| "invalid FF fixture")?;
        let Ok(Continue(Event::FlowControl(cts))) = client.receive(&first, 1, 2) else {
            return Err("first frame requires CTS");
        };
        if cts.frame.id() != 0x7E0 || cts.frame.data() != [0x30, 4, 5, 0, 0, 0, 0, 0] {
            return Err("wrong CTS route or block parameters");
        }
        if client.tx_completed(cts.token, 3) != Ok(Event::Ignored) {
            return Err("CTS completion");
        }
        let last =
            CanFrame::new(0x7E8, &[0x21, 4, 5, 6, 7, 0xAA, 0xAA, 0xAA]).map_err(|_error| "invalid CF fixture")?;
        let Ok(Break(response)) = client.receive(&last, 1, 4) else {
            return Err("missing owned response");
        };
        let request = Request::Obd(5);
        let next = client.start(request, 5).map_err(|_error| "OBD admission")?;
        if client.tx_completed(next.token, 6) != Ok(Event::Ignored) {
            return Err("OBD request completion");
        }
        let negative = CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x31]).map_err(|_error| "invalid NRC fixture")?;
        if client.receive(&negative, 1, 7) != Ok(Continue(Event::Negative { request, nrc: 0x31 })) || client.active() {
            return Err("NRC did not end the second request");
        }
        if response.request != start
            || response.received_at_ms != 4
            || response.bytes.as_slice() != [1, 2, 3, 4, 5, 6, 7]
        {
            return Err("DID headers, padding, or later data leaked into publication");
        }
        Ok(())
    }

    /// The caller retains a complete independent response after reassembly storage is reused.
    ///
    /// # Panics
    ///
    /// Reports the first failed handoff, correlation or payload invariant.
    #[test]
    fn segmented_publication_survives_receiver_reuse() {
        assert_eq!(retain_segmented_reply(), Ok(()), "segmented publication");
    }
}
