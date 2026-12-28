//! One outstanding command, checked epochs and immutable transaction deadlines.
//!
//! All examples exercise a local parser with synthetic notifications. No radio or ECU operation is performed.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::ble::session::{Command, Mode, Session};
//! use dashboard_core::ble::session::Error;
//! let mut session = Session::new(Mode::AdapterOnly);
//! let completed = session.connect(1,0)
//!     .and_then(|()| session.begin(Command::Identity,1,100))
//!     .and_then(|tx| session.sent(tx.token,2))
//!     .and_then(|()| session.notify(1,1,b"ELM327 v2.3\r>",3));
//! assert!(matches!(completed, Ok(Some(done)) if done.completed_ms==3),"identity prompt at 3 ms");
//! assert_eq!(session.notify(1,3,b"",4),Err(Error::NotificationLoss),"sequence gap");
//! assert!(!session.connected(),"a loss forces reconnect");
//! ```
use core::{fmt, mem};

use heapless::Vec;

use super::elm;
use crate::diagnostics::obd::Payload;
use crate::diagnostics::request::{Reply, Request};

/// Maximum accepted bytes in one ingress notification.
pub const MAX_NOTIFICATION: usize = 244;
/// Maximum total notification bytes consumed by one transaction, including whitespace.
pub const MAX_TRANSACTION_BYTES: usize = 1024;
/// Maximum caller-selected transaction budget in milliseconds; pending replies never extend it.
pub const MAX_DEADLINE_MS: u64 = 5_000;

/// Explicit traffic authority; real adapter sessions never issue ECU reads.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Error, Mode, QualifiedRead, Session};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let blocked = session
///     .connect(1, 0)
///     .and_then(|()| QualifiedRead::synthetic_obd(5))
///     .and_then(|read| session.begin(Command::Read(read), 1, 100));
/// assert!(
///     matches!(blocked, Err(Error::Unqualified)),
///     "the adapter cannot issue synthetic reads"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Initialize and identify an adapter only; reject every diagnostic read command.
    AdapterOnly,
    /// Separate synthetic test service permits bounded fixture reads after initialization.
    SyntheticPeer,
}

/// One ordered adapter configuration command; successful OK/prompt advances exactly one step.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{INITIALIZATION, Init};
/// assert_eq!(
///     INITIALIZATION.first(),
///     Some(&Init::EchoOff),
///     "disable echoes first"
/// );
/// assert_eq!(
///     INITIALIZATION.last(),
///     Some(&Init::EngineFilter),
///     "set the receive filter last"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Init {
    /// ATE0: disable command echo, while the parser tolerates one initial exact echo.
    EchoOff,
    /// ATL0: disable generated linefeeds.
    LinefeedsOff,
    /// ATS1: retain spaces required by the raw CAN grammar.
    SpacesOn,
    /// ATH1: include CAN identifier headers.
    HeadersOn,
    /// ATD1: include explicit DLC digits.
    DlcOn,
    /// ATM0: disable automatic protocol persistence in the adapter.
    MemoryOff,
    /// ATSP6: select 11-bit CAN at 500 kbit/s.
    Can11Bit500K,
    /// ATCEA: restore normal CAN addressing.
    NormalAddressing,
    /// ATCAF0: disable adapter ISO-TP formatting, retaining raw CAN/PCI bytes.
    RawCan,
    /// ATCFC1: let the adapter provide ISO-TP flow control.
    AutomaticFlowControl,
    /// ATSH7E0: select the engine request CAN identifier for synthetic fixture reads.
    EngineHeader,
    /// ATCRA7E8: filter raw CAN replies to the expected engine response identifier.
    EngineFilter,
}
/// Mandatory initialization order before any synthetic read; each command needs an OK and prompt.
pub const INITIALIZATION: [Init; 12] = [
    Init::EchoOff,
    Init::LinefeedsOff,
    Init::SpacesOn,
    Init::HeadersOn,
    Init::DlcOn,
    Init::MemoryOff,
    Init::Can11Bit500K,
    Init::NormalAddressing,
    Init::RawCan,
    Init::AutomaticFlowControl,
    Init::EngineHeader,
    Init::EngineFilter,
];

/// Privately constructed synthetic read contract; carries no real-vehicle qualification.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Error, QualifiedRead};
/// use dashboard_core::diagnostics::request::Request;
/// let read = QualifiedRead::synthetic_obd(5);
/// assert_eq!(
///     read.map(QualifiedRead::request),
///     Ok(Request::Obd(5)),
///     "coolant fixture"
/// );
/// assert_eq!(
///     QualifiedRead::synthetic_obd(0xFF),
///     Err(Error::Unqualified),
///     "unsupported PID"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QualifiedRead {
    /// Read-only service and echoed PID/DID expected in the response.
    request: Request,
    /// Exact positive-response data width after service/identifier prefix.
    width: u8,
}
impl QualifiedRead {
    /// Qualification is for a synthetic test peer only, never a vehicle.
    ///
    /// Returns the fixture contract for `pid`: supported-page 00/20/40 use four bytes,
    /// temperature 05/0F/5C one, module voltage 42 two; other PIDs return Unqualified.
    ///
    /// # Errors
    ///
    /// Return [`Error::Unqualified`] for any PID outside the synthetic list.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Error, QualifiedRead};
    /// use dashboard_core::diagnostics::request::Request;
    /// assert_eq!(
    ///     QualifiedRead::synthetic_obd(0x42).map(QualifiedRead::request),
    ///     Ok(Request::Obd(0x42)),
    ///     "voltage fixture"
    /// );
    /// assert_eq!(
    ///     QualifiedRead::synthetic_obd(6),
    ///     Err(Error::Unqualified),
    ///     "unsupported PID"
    /// );
    /// ```
    #[inline]
    pub const fn synthetic_obd(pid: u8) -> Result<Self, Error> {
        let Some(layout) = Payload::for_pid(pid) else {
            return Err(Error::Unqualified);
        };
        let width = layout.width();
        Ok(Self {
            request: Request::Obd(pid),
            width,
        })
    }

    /// Construct a synthetic echo and width fixture, without a DID conversion or vehicle source.
    ///
    /// Returns a synthetic read of `did` requiring `width` data bytes in 1..=61;
    /// zero/oversized width returns Length. DID bytes are echoed, not semantically qualified.
    ///
    /// # Errors
    ///
    /// Return [`Error::Length`] for zero data bytes or a width exceeding the 64-byte assembly with its prefix.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Error, QualifiedRead};
    /// use dashboard_core::diagnostics::request::Request;
    /// let longest = QualifiedRead::synthetic_did(0x1234, 61);
    /// assert_eq!(
    ///     longest.map(QualifiedRead::request),
    ///     Ok(Request::ReadDid(0x1234)),
    ///     "64 bytes with prefix"
    /// );
    /// assert_eq!(
    ///     QualifiedRead::synthetic_did(0x1234, 62),
    ///     Err(Error::Length),
    ///     "too wide"
    /// );
    /// ```
    #[inline]
    pub const fn synthetic_did(
        did: u16,
        width: u8,
    ) -> Result<Self, Error> {
        if width == 0 || usize::from(width) > elm::PAYLOAD_CAPACITY - 3 {
            return Err(Error::Length);
        }
        Ok(Self {
            request: Request::ReadDid(did),
            width,
        })
    }

    /// Returns `self`'s read-only service/identifier request without changing its authority.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::QualifiedRead;
    /// use dashboard_core::diagnostics::request::Request;
    /// let source = QualifiedRead::synthetic_did(0xABCD, 1);
    /// assert!(matches!(source,Ok(read) if QualifiedRead::request(read)==Request::ReadDid(0xABCD)), "retain both identifier bytes");
    /// ```
    #[inline]
    #[must_use = "inspect the underlying read request"]
    pub const fn request(self) -> Request { self.request }
}

/// One transaction type admitted by mode and initialization state.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Mode, Session};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let request = session.connect(1,0).and_then(|()|session.begin(Command::Identity,1,100));
/// assert!(matches!(request,Ok(tx) if tx.bytes.as_slice()==b"ATI\r"),"identity command");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Perform the next ordered initialization command.
    Initialize(
        /// Required current initialization step.
        Init,
    ),
    /// Request ATI adapter identity; allowed independently of initialization completion.
    Identity,
    /// Execute a bounded read only in fully initialized synthetic-peer mode.
    Read(
        /// Synthetic request and exact positive data width.
        QualifiedRead,
    ),
}
/// Exact write acknowledgment/completion identity, nonreused across connection epochs.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Error, Mode, Session, Token};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let request = session
///     .connect(1, 0)
///     .and_then(|()| session.begin(Command::Identity, 1, 100));
/// let token: Result<Token, Error> = request.map(|tx| tx.token);
/// let duplicate = token.and_then(|issued| {
///     session.sent(issued, 2)?;
///     session.sent(issued, 3)
/// });
/// assert_eq!(duplicate, Err(Error::Token), "one write acknowledgment");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// Strictly increasing connection epoch supplied by the owner.
    epoch: u64,
    /// Checked transaction serial, retained across reconnects and never wrapped.
    serial: u64,
}
/// Owned command bytes and identity returned to the GATT writer.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Mode, Session, Transmission};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let request = session
///     .connect(1, 0)
///     .and_then(|()| session.begin(Command::Identity, 1, 100));
/// let bytes = request
///     .as_ref()
///     .map(|tx: &Transmission| tx.bytes.as_slice());
/// assert_eq!(bytes, Ok(b"ATI\r".as_slice()), "one final CR");
/// ```
#[derive(Debug)]
pub struct Transmission {
    /// Token that must be returned once the complete GATT write finishes.
    pub token: Token,
    /// ASCII command with final CR, at most 32 bytes; diagnostic requests include raw PCI/padding.
    pub bytes: Vec<u8, 32>,
}
/// Recognized adapter text error, distinct from a valid diagnostic response.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Mode, Session};
/// use dashboard_core::ble::session::{AdapterError,Response};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let completed = session.connect(1,0)
///     .and_then(|()| session.begin(Command::Identity,1,100))
///     .and_then(|tx| session.sent(tx.token,2))
///     .and_then(|()| session.notify(1,1,b"CAN ERROR\r>",3));
/// assert!(matches!(completed,Ok(Some(done)) if done.response==Response::AdapterError(AdapterError::Can)),"adapter status");
/// assert!(!session.connected(),"failed command closes the epoch");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterError {
    /// Adapter returned `?` for an unrecognized command.
    UnknownCommand,
    /// Adapter returned STOPPED.
    Stopped,
    /// Adapter returned CAN ERROR.
    Can,
    /// Adapter returned BUS ERROR or BUS INIT: ERROR.
    Bus,
    /// Adapter returned BUFFER FULL.
    BufferFull,
    /// Adapter returned UNABLE TO CONNECT.
    UnableToConnect,
}
/// Prompt-completed response; negative/pending/no-data/error outcomes are never samples.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Mode, Session};
/// use dashboard_core::ble::session::Response;
/// let mut session = Session::new(Mode::AdapterOnly);
/// let completed = session.connect(1,0)
///     .and_then(|()| session.begin(Command::Identity,1,100))
///     .and_then(|tx| session.sent(tx.token,2))
///     .and_then(|()| session.notify(1,1,b"ELM327 v2.3\r>",3));
/// let reply=completed.map(|value|value.map(|done|done.response));
/// assert!(matches!(reply,Ok(Some(Response::Identity(line))) if line.as_slice()==b"ELM327 v2.3"),"strip the prompt");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum Response {
    /// Initialization returned exact OK.
    Ok,
    /// Identity line matched an allowed adapter prefix; does not prove genuine hardware.
    Identity(
        /// Original bounded printable identity line.
        Vec<u8, { elm::LINE_CAPACITY }>,
    ),
    /// Synthetic read echoed exact service/identifier and expected data width.
    Diagnostic(
        /// Full diagnostic response including service/identifier prefix.
        Vec<u8, { elm::PAYLOAD_CAPACITY }>,
    ),
    /// Diagnostic negative response with service echo and exact framing.
    Negative(
        /// Raw negative response code other than pending 0x78.
        u8,
    ),
    /// Prompt arrived after response-pending, invalidating the session rather than extending budget.
    Pending,
    /// Adapter returned NO DATA; does not publish a numeric zero.
    NoData,
    /// Adapter reported a recognized failure line.
    AdapterError(
        /// Specific adapter error classification.
        AdapterError,
    ),
}
/// One response finalized by a prompt, with immutable request identity and actual receipt times.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Completion, Mode, Session};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let completed = session
///     .connect(1, 0)
///     .and_then(|()| session.begin(Command::Identity, 1, 100))
///     .and_then(|tx| session.sent(tx.token, 2))
///     .and_then(|()| session.notify(1, 1, b"ELM327 v2.3\r>", 3));
/// let times =
///     completed.map(|value| value.map(|done: Completion| (done.started_ms, done.completed_ms)));
/// assert_eq!(
///     times,
///     Ok(Some((1, 3))),
///     "admission and prompt receipt in milliseconds"
/// );
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    /// Exact transaction token originally issued for its command bytes.
    pub token: Token,
    /// Command that produced this response.
    pub command: Command,
    /// Authority mode under which the transaction was admitted.
    pub mode: Mode,
    /// Parsed response; only synthetic Diagnostic is a successful diagnostic fixture reply.
    pub response: Response,
    /// Boot-relative admission time in milliseconds.
    pub started_ms: u64,
    /// Boot-relative milliseconds of notification containing the final prompt.
    pub completed_ms: u64,
}
/// Session admission/protocol error; clock/exhaustion are terminal for the instance.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Error, Mode, Session};
/// let mut session = Session::new(Mode::AdapterOnly);
/// assert_eq!(
///     session.connect(0, 0),
///     Err(Error::Epoch),
///     "zero is not a connection epoch"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No current connected epoch is valid.
    Disconnected,
    /// Connection epoch is stale/nonincreasing or notification belongs to another epoch.
    Epoch,
    /// Another command is already outstanding.
    Busy,
    /// Real-adapter mode or unsupported synthetic PID prohibits a read.
    Unqualified,
    /// Initialization step is out of order or synthetic reads began too early.
    Initialization,
    /// TX acknowledgment token is stale, absent or already acknowledged.
    Token,
    /// Ingress notification counter skipped/repeated a value; queued data cannot be trusted.
    NotificationLoss,
    /// Budget, expected width or raw diagnostic framing length is invalid.
    Length,
    /// Notification/transaction/payload work exceeded its bounded capacity.
    Overflow,
    /// Monotonic clock regressed; instance cannot reconnect afterward.
    Clock,
    /// Immutable transaction deadline reached or passed.
    Timeout,
    /// Epoch-independent serial, notification sequence or deadline arithmetic exhausted.
    Exhausted,
    /// Unexpected echo/status/prompt ordering or notification before TX acknowledgment.
    Unexpected,
    /// ASCII/CAN/ISO-TP parser rejected the reply.
    Parse(
        /// Specific bounded parser failure.
        elm::Error,
    ),
    /// Service/identifier/negative-response shape disagreed, or pending limit was exceeded.
    Reply,
}

/// Single active transaction context; only one mutable owner can advance its receive state.
struct Active {
    /// Admitted command and its synthetic read width if applicable.
    command: Command,
    /// Epoch/serial identity required by TX acknowledgment.
    token: Token,
    /// Boot-relative start time in milliseconds.
    started_ms: u64,
    /// Exclusive absolute deadline in milliseconds, never extended by received data.
    deadline_ms: u64,
    /// Complete GATT write has been acknowledged locally.
    sent: bool,
    /// The optional exact command echo has already been consumed.
    echo: bool,
    /// Total notification bytes seen for this command, including delimiters/padding.
    bytes_seen: usize,
    /// Number of response-pending messages received, capped at three.
    pending_count: u8,
}

/// Bounded single-flight ASCII session; transport owner supplies fresh epochs and ingress counts.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::session::{Command, Mode, Session};
/// let mut session = Session::new(Mode::AdapterOnly);
/// let completed = session.connect(1,0)
///     .and_then(|()| session.begin(Command::Identity,1,100))
///     .and_then(|tx| session.sent(tx.token,2))
///     .and_then(|()| session.notify(1,1,b"ELM327 v2.3\r>",3));
/// assert!(matches!(completed,Ok(Some(done)) if done.command==Command::Identity),"prompt completed identity");
/// assert!(session.connected() && !session.busy(),"one completed command");
/// ```
pub struct Session {
    /// Immutable adapter-only versus separate synthetic-peer authority.
    mode: Mode,
    /// Last connected epoch, retained across invalidation.
    epoch: u64,
    /// Last issued TX serial, retained across connections and checked for exhaustion.
    serial: u64,
    /// Last accepted notification ingress sequence in the current epoch.
    sequence: u64,
    /// Latest accepted boot-relative observation time in milliseconds.
    last_ms: u64,
    /// Current epoch is usable; invalidation clears this before any reconnect.
    connected: bool,
    /// Irrecoverable clock/exhaustion error preventing reconnect on this instance.
    terminal: Option<Error>,
    /// Count of successfully prompted initialization commands in the fixed sequence.
    initialized: usize,
    /// Outstanding command context, absent outside a transaction.
    active: Option<Active>,
    /// Incremental ASCII framing for the current transaction.
    parser: elm::Parser,
    /// Parsed response awaiting prompt; Pending may be replaced by a later final response.
    response: Option<Response>,
    /// Current raw ISO-TP payload assembly, bounded to 64 bytes.
    payload: Vec<u8, { elm::PAYLOAD_CAPACITY }>,
    /// Expected ISO-TP payload length from SF/FF, reset on new/pending reply.
    total: usize,
    /// Next expected consecutive-frame sequence nibble, wrapping modulo 16.
    next_frame: u8,
}
impl Session {
    /// Returns a disconnected session with immutable authority `mode`, zero identities
    /// and no parser history. Owner must establish a fresh transport before connecting it.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Mode, Session};
    /// let session = Session::new(Mode::SyntheticPeer);
    /// assert!(!session.connected(), "the owner must connect first");
    /// assert!(!session.busy(), "no active request");
    /// ```
    #[inline]
    #[must_use = "retain the session across its connection epochs"]
    pub const fn new(mode: Mode) -> Self {
        Self {
            mode,
            epoch: 0,
            serial: 0,
            sequence: 0,
            last_ms: 0,
            connected: false,
            terminal: None,
            initialized: 0,
            active: None,
            parser: elm::Parser::new(),
            response: None,
            payload: Vec::new(),
            total: 0,
            next_frame: 1,
        }
    }

    /// Start a new connection epoch.
    ///
    /// The owner must reconnect, discard old RX/TX work and establish a fresh
    /// notification stream before calling this. A larger number alone is no flush.
    /// Returns unit after activating strictly newer nonzero `epoch` at boot-relative
    /// `now_ms`, clearing transaction/initialization state and resetting notification count.
    /// Stale epoch returns Epoch without mutation; backward time invalidates and latches
    /// Clock. Existing terminal clock/exhaustion failures reject all reconnect attempts.
    ///
    /// # Errors
    ///
    /// Reject reused epochs, clock regression and latched terminal failures.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Error, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// assert_eq!(session.connect(1, 7), Ok(()), "first connection");
    /// assert_eq!(session.connect(1, 8), Err(Error::Epoch), "no reuse");
    /// assert!(
    ///     session.connected(),
    ///     "stale callbacks preserve the live epoch"
    /// );
    /// ```
    #[inline]
    pub fn connect(
        &mut self,
        epoch: u64,
        now_ms: u64,
    ) -> Result<(), Error> {
        if let Some(error) = self.terminal {
            return Err(error);
        }
        if epoch <= self.epoch {
            return Err(Error::Epoch);
        }
        if now_ms < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.invalidate();
        self.epoch = epoch;
        self.sequence = 0;
        self.last_ms = now_ms;
        self.connected = true;
        Ok(())
    }

    /// Start one transaction without acknowledging its write.
    ///
    /// Admits `command` in `self` at boot-relative `now_ms` with immutable `budget_ms`
    /// in 1..=5000, returning owned ASCII bytes and a checked token. Allows one active
    /// command, enforces initialization order and confines all reads to synthetic mode.
    /// Admission errors retain current work except temporal/exhaustion failures, which
    /// invalidate the session. A successful begin resets parsing but does not acknowledge TX.
    ///
    /// # Errors
    ///
    /// Reject disconnected, busy, unqualified or out-of-order work, invalid budgets and timing or identity exhaustion.
    /// Request framing and capacity errors occur before the serial is issued.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Mode, Session};
    /// use dashboard_core::ble::session::Error;
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let request = session.connect(1,0).and_then(|()|session.begin(Command::Identity,1,100));
    /// assert!(matches!(request,Ok(tx) if tx.bytes.as_slice()==b"ATI\r"),"identity");
    /// assert!(matches!(session.begin(Command::Identity,2,100),Err(Error::Busy)),"one outstanding command");
    /// ```
    #[inline]
    pub fn begin(
        &mut self,
        command: Command,
        now_ms: u64,
        budget_ms: u64,
    ) -> Result<Transmission, Error> {
        self.tick(now_ms)?;
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        if self.sequence == u64::MAX {
            return self.fail(Error::Exhausted);
        }
        if let Command::Read(_) = command {
            if self.mode != Mode::SyntheticPeer {
                return Err(Error::Unqualified);
            }
            if self.initialized != INITIALIZATION.len() {
                return Err(Error::Initialization);
            }
        }
        if let Command::Initialize(init) = command
            && INITIALIZATION.get(self.initialized) != Some(&init)
        {
            return Err(Error::Initialization);
        }
        if budget_ms == 0 || budget_ms > MAX_DEADLINE_MS {
            return Err(Error::Length);
        }
        let Some(deadline_ms) = now_ms.checked_add(budget_ms) else {
            return self.fail(Error::Exhausted);
        };
        let Some(serial) = self.serial.checked_add(1) else {
            return self.fail(Error::Exhausted);
        };
        let bytes = encode(command)?;
        self.serial = serial;
        let token = Token {
            epoch: self.epoch,
            serial,
        };
        self.parser = elm::Parser::new();
        self.response = None;
        self.payload.clear();
        self.total = 0;
        self.next_frame = 1;
        self.active = Some(Active {
            command,
            token,
            started_ms: now_ms,
            deadline_ms,
            sent: false,
            echo: false,
            bytes_seen: 0,
            pending_count: 0,
        });
        Ok(Transmission { token, bytes })
    }

    /// Acknowledge a complete local GATT write.
    ///
    /// The owner must
    /// retain/queue early notifications until this callback, or invalidate.
    /// Returns unit after marking exact active unsent `token` sent at boot-relative
    /// `now_ms`; wrong/already-sent tokens return Token before advancing the clock.
    /// Temporal failure invalidates the session. This is not proof of ECU receipt.
    ///
    /// # Errors
    ///
    /// Reject stale or duplicate tokens without advancing time. A valid token still requires a live deadline.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Error, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let request = session
    ///     .connect(1, 0)
    ///     .and_then(|()| session.begin(Command::Identity, 1, 100));
    /// let sent = request.and_then(|tx| {
    ///     session.sent(tx.token, 2)?;
    ///     session.sent(tx.token, 101)
    /// });
    /// assert_eq!(
    ///     sent,
    ///     Err(Error::Token),
    ///     "duplicate token before time checks"
    /// );
    /// assert!(
    ///     session.connected(),
    ///     "the rejected callback did not expire the request"
    /// );
    /// ```
    #[inline]
    pub fn sent(
        &mut self,
        token: Token,
        now_ms: u64,
    ) -> Result<(), Error> {
        if !self
            .active
            .as_ref()
            .is_some_and(|active| active.token == token && !active.sent)
        {
            return Err(Error::Token);
        }
        self.tick(now_ms)?;
        self.active.as_mut().ok_or(Error::Token)?.sent = true;
        Ok(())
    }

    /// Process one notification in the current connection epoch.
    ///
    /// Sequence counts notifications at ingress, before a bounded queue can
    /// drop them. The first notification of each connection is sequence one.
    /// Consumes `bytes` for exact `epoch` and next ingress `sequence` at boot-relative
    /// `now_ms`. Returns `None` while accumulating, or one Completion only after the prompt.
    /// Old epochs return Epoch without mutation. Lost sequence, early TX, foreign/malformed
    /// reply, non-CR/LF post-prompt data, or bounds/deadline errors invalidate the session.
    /// Empty notifications still consume sequence. Idle CR/LF is accepted; failed reply
    /// outcomes return a completion but disconnect logically and reset initialization.
    /// No partial positive payload escapes; caller must invalidate on cancelled/partial TX.
    ///
    /// # Errors
    ///
    /// Reject stale epochs without mutation. In the current epoch, unexpected bytes, malformed replies, sequence loss,
    /// time and capacity failures retire the session.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Mode, Session};
    /// use dashboard_core::ble::session::Error;
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let completed = session.connect(1,0)
    ///     .and_then(|()| session.begin(Command::Identity,1,100))
    ///     .and_then(|tx| session.sent(tx.token,2))
    ///     .and_then(|()| session.notify(1,1,b"ELM327 v2.3\r>",3));
    /// assert!(matches!(completed,Ok(Some(done)) if done.completed_ms==3),"final prompt");
    /// assert_eq!(session.notify(1,3,b"",4),Err(Error::NotificationLoss),"sequence two is missing");
    /// assert!(!session.connected(),"a gap invalidates the epoch");
    /// ```
    #[inline]
    pub fn notify(
        &mut self,
        epoch: u64,
        sequence: u64,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<Option<Completion>, Error> {
        // Old callbacks cannot advance this session's clock or cancel its work.
        if epoch != self.epoch {
            return Err(Error::Epoch);
        }
        self.tick(now_ms)?;
        let Some(next) = self.sequence.checked_add(1) else {
            return self.fail(Error::Exhausted);
        };
        if sequence != next {
            return self.fail(Error::NotificationLoss);
        }
        self.sequence = sequence;
        if bytes.len() > MAX_NOTIFICATION {
            return self.fail(Error::Overflow);
        }
        let Some(active) = self.active.as_mut() else {
            if bytes.iter().all(|byte| matches!(*byte, b'\r' | b'\n')) {
                return Ok(None);
            }
            return self.fail(Error::Unexpected);
        };
        if !active.sent {
            return self.fail(Error::Unexpected);
        }
        let Some(total) = active
            .bytes_seen
            .checked_add(bytes.len())
            .filter(|count| *count <= MAX_TRANSACTION_BYTES)
        else {
            return self.fail(Error::Overflow);
        };
        active.bytes_seen = total;
        let mut prompt = false;
        for byte in bytes {
            if prompt {
                if !matches!(*byte, b'\r' | b'\n') {
                    return self.fail(Error::Unexpected);
                }
                continue;
            }
            let event = match self.parser.push(*byte) {
                Ok(event) => event,
                Err(error) => return self.fail(Error::Parse(error)),
            };
            match event {
                elm::Event::None => {}
                elm::Event::Line(line) => {
                    if let Err(error) = self.line(&line) {
                        return self.fail(error);
                    }
                }
                elm::Event::Prompt => prompt = true,
            }
        }
        if !prompt {
            return Ok(None);
        }
        let Some(response) = self.response.take() else {
            return self.fail(Error::Parse(elm::Error::Incomplete));
        };
        let Some(finished) = self.active.take() else {
            return self.fail(Error::Unexpected);
        };
        if matches!(response, Response::Ok) && matches!(finished.command, Command::Initialize(_)) {
            let Some(progress) = self
                .initialized
                .checked_add(1)
                .filter(|count| *count <= INITIALIZATION.len())
            else {
                return self.fail(Error::Initialization);
            };
            self.initialized = progress;
        }
        if !matches!(response, Response::Ok | Response::Identity(_) | Response::Diagnostic(_)) {
            self.invalidate();
        }
        Ok(Some(Completion {
            token: finished.token,
            command: finished.command,
            mode: self.mode,
            response,
            started_ms: finished.started_ms,
            completed_ms: now_ms,
        }))
    }

    /// Check connection time and the outstanding transaction deadline.
    ///
    /// Advances `self`'s boot-relative `now_ms`, returning unit while connected and before
    /// the active deadline. Disconnected returns Disconnected; reversed time or deadline
    /// equality invalidates the session. Clock is terminal, timeout permits a fresh epoch.
    ///
    /// # Errors
    ///
    /// Reject a disconnected session, backward time or a reached deadline. Clock regression is terminal.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Error, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let request = session
    ///     .connect(1, 0)
    ///     .and_then(|()| session.begin(Command::Identity, 1, 100));
    /// assert_eq!(
    ///     request.and_then(|_| session.tick(100)),
    ///     Ok(()),
    ///     "before deadline"
    /// );
    /// assert_eq!(
    ///     session.tick(101),
    ///     Err(Error::Timeout),
    ///     "deadline equality expires the transaction"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now_ms: u64,
    ) -> Result<(), Error> {
        if !self.connected {
            return Err(Error::Disconnected);
        }
        if now_ms < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now_ms;
        if self.active.as_ref().is_some_and(|active| now_ms >= active.deadline_ms) {
            return self.fail(Error::Timeout);
        }
        Ok(())
    }

    /// Retire the epoch on disconnect, flash park, notification loss, partial TX or cancellation.
    ///
    /// Resume requires a strictly newer connection epoch and initialization.
    /// Clears `self`'s connection, active work, initialization and parser/response payload,
    /// returning unit. Retains epoch/serial/clock and terminal fault so stale work cannot
    /// regain authority; owner must still disconnect/drain the physical transport separately.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Error, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let request = session
    ///     .connect(1, 0)
    ///     .and_then(|()| session.begin(Command::Identity, 1, 100));
    /// assert!(request.is_ok(), "admitted request");
    /// session.invalidate();
    /// assert!(
    ///     !session.busy() && !session.connected(),
    ///     "release logical ownership"
    /// );
    /// assert_eq!(
    ///     session.connect(1, 2),
    ///     Err(Error::Epoch),
    ///     "require a new stream"
    /// );
    /// ```
    #[inline]
    pub fn invalidate(&mut self) {
        self.connected = false;
        self.initialized = 0;
        self.active = None;
        self.response = None;
        self.payload.clear();
        self.parser = elm::Parser::new();
    }

    /// Returns whether `self` currently admits work in a valid logical connection epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// assert!(!session.connected(), "initial state");
    /// assert_eq!(session.connect(1, 0), Ok(()), "fresh epoch");
    /// assert!(session.connected(), "logical connection active");
    /// ```
    #[inline]
    #[must_use = "a retired epoch cannot admit work"]
    pub const fn connected(&self) -> bool { self.connected }

    /// Returns whether `self` has one outstanding command awaiting prompt completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// let request = session
    ///     .connect(1, 0)
    ///     .and_then(|()| session.begin(Command::Identity, 1, 100));
    /// assert_eq!(
    ///     request.and_then(|tx| session.sent(tx.token, 2)),
    ///     Ok(()),
    ///     "complete local write"
    /// );
    /// assert!(session.busy(), "still waiting for the prompt");
    /// ```
    #[inline]
    #[must_use = "an active request must complete or be invalidated"]
    pub const fn busy(&self) -> bool { self.active.is_some() }

    /// Returns `self`'s next ordered initialization step, or `None` after all twelve succeed.
    /// This reports progress even when disconnected; it does not authorize transmission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::session::{Command, INITIALIZATION, Init, Mode, Session};
    /// let mut session = Session::new(Mode::AdapterOnly);
    /// assert_eq!(
    ///     session.next_initialization(),
    ///     Some(Init::EchoOff),
    ///     "first step"
    /// );
    /// let reply = session
    ///     .connect(1, 0)
    ///     .and_then(|()| session.begin(Command::Initialize(Init::EchoOff), 1, 100))
    ///     .and_then(|tx| session.sent(tx.token, 2))
    ///     .and_then(|()| session.notify(1, 1, b"OK\r>", 3));
    /// assert!(matches!(reply, Ok(Some(_))), "accepted first step");
    /// assert_eq!(
    ///     session.next_initialization(),
    ///     Some(Init::LinefeedsOff),
    ///     "advance once"
    /// );
    /// for (sequence, step) in (2_u64..).zip(INITIALIZATION.into_iter().skip(1)) {
    ///     let ok = session
    ///         .begin(Command::Initialize(step), 4, 100)
    ///         .and_then(|tx| session.sent(tx.token, 4))
    ///         .and_then(|()| session.notify(1, sequence, b"OK\r>", 4));
    ///     assert!(matches!(ok, Ok(Some(_))), "remaining initialization");
    /// }
    /// assert_eq!(
    ///     session.next_initialization(),
    ///     None,
    ///     "all ordered commands have completed"
    /// );
    /// ```
    #[inline]
    #[must_use = "only the next ordered initialization step may advance"]
    pub fn next_initialization(&self) -> Option<Init> { INITIALIZATION.get(self.initialized).copied() }

    /// Invalidates `self` and returns the supplied `error` for any expected output type;
    /// Clock/Exhausted also latch terminal state that blocks all later connect calls.
    ///
    /// # Errors
    ///
    /// Always return `error` after retiring the current epoch.
    ///
    /// A loss closes the epoch and a reversed clock blocks reconnection in
    /// [`timeout_loss_disconnect_and_clock_regression_invalidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    fn fail<T>(
        &mut self,
        error: Error,
    ) -> Result<T, Error> {
        if matches!(error, Error::Exhausted | Error::Clock) {
            self.terminal = Some(error);
        }
        self.invalidate();
        Err(error)
    }

    /// Consumes complete ASCII `line` for `self`'s active command, returning unit after
    /// optional exact echo, status, identity or raw CAN admission. Rejects duplicate/
    /// reordered responses; Pending clears assembly for a possible final reply.
    /// Errors may partially update receive state and must be followed by invalidation.
    ///
    /// # Errors
    ///
    /// Reject missing active work, invalid order or an invalid status or payload.
    ///
    /// The first exact echo is accepted and a repeated echo retires the epoch in
    /// [`echoes_are_consumed_once_and_early_notifications_require_owner_queue`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    fn line(
        &mut self,
        line: &[u8],
    ) -> Result<(), Error> {
        let active = self.active.as_mut().ok_or(Error::Unexpected)?;
        let encoded = encode(active.command)?;
        if encoded.strip_suffix(b"\r") == Some(line) {
            if active.echo || self.response.is_some() || !self.payload.is_empty() {
                return Err(Error::Unexpected);
            }
            active.echo = true;
            return Ok(());
        }
        if let Some(response) = self.response.as_ref() {
            if *response != Response::Pending {
                return Err(Error::Unexpected);
            }
            self.response = None;
            self.payload.clear();
            self.total = 0;
            self.next_frame = 1;
        }
        let recognized = match line {
            b"NO DATA" => Some(Response::NoData),
            b"?" => Some(Response::AdapterError(AdapterError::UnknownCommand)),
            b"STOPPED" => Some(Response::AdapterError(AdapterError::Stopped)),
            b"CAN ERROR" => Some(Response::AdapterError(AdapterError::Can)),
            b"BUS ERROR" | b"BUS INIT: ERROR" => Some(Response::AdapterError(AdapterError::Bus)),
            b"BUFFER FULL" => Some(Response::AdapterError(AdapterError::BufferFull)),
            b"UNABLE TO CONNECT" => Some(Response::AdapterError(AdapterError::UnableToConnect)),
            _ => None,
        };
        if let Some(status) = recognized {
            if !self.payload.is_empty() {
                return Err(Error::Unexpected);
            }
            self.response = Some(status);
            return Ok(());
        }
        match active.command {
            Command::Initialize(_) if line == b"OK" => self.response = Some(Response::Ok),
            Command::Identity
                if line.starts_with(b"ELM327 ")
                    || line.starts_with(b"STN")
                    || line.starts_with(b"OBDLink ")
                    || line.starts_with(b"vLinker ") =>
            {
                self.response = Some(Response::Identity(
                    Vec::from_slice(line).map_err(|_capacity| Error::Length)?,
                ));
            }
            Command::Read(read) => self.receive_frame(read, line)?,
            Command::Initialize(_) | Command::Identity => return Err(Error::Unexpected),
        }
        Ok(())
    }

    /// Parses raw CAN `line` for synthetic `read` into `self`'s bounded ISO-TP assembly,
    /// returning unit after validating source 0x7E8, PCI/sequence, service/identifier echo
    /// and exact positive width. Allows at most three pending responses without extending
    /// deadline. Errors can leave partial assembly and require session invalidation.
    ///
    /// # Errors
    ///
    /// Reject foreign frames, malformed lengths, invalid order or mismatched response identifiers.
    ///
    /// Truncated single, first and consecutive frames reject the partial payload in
    /// [`truncated_pci_chunks_retire_the_session`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    fn receive_frame(
        &mut self,
        read: QualifiedRead,
        line: &[u8],
    ) -> Result<(), Error> {
        let frame = elm::frame(line).map_err(Error::Parse)?;
        if frame.id() != 0x7E8 {
            return Err(Error::Parse(elm::Error::Foreign));
        }
        let (&pci, body) = frame.data().split_first().ok_or(Error::Length)?;
        let nibble = pci & 15;
        let chunk = match pci >> 4_u32 {
            0 => {
                if !self.payload.is_empty() || !(1..=7).contains(&nibble) {
                    return Err(Error::Length);
                }
                self.total = usize::from(nibble);
                body.get(..self.total).ok_or(Error::Length)?
            }
            1 => {
                if !self.payload.is_empty() || body.len() != 7 {
                    return Err(Error::Length);
                }
                let (&low, first) = body.split_first().ok_or(Error::Length)?;
                self.total = usize::from(u16::from_be_bytes([nibble, low]));
                if !(8..=elm::PAYLOAD_CAPACITY).contains(&self.total) {
                    return Err(Error::Overflow);
                }
                first
            }
            2 => {
                if self.payload.is_empty() || self.payload.len() >= self.total || nibble != self.next_frame {
                    return Err(Error::Parse(elm::Error::Sequence));
                }
                let remaining = self.total.checked_sub(self.payload.len()).ok_or(Error::Length)?;
                let consecutive = body.get(..remaining.min(7)).ok_or(Error::Length)?;
                self.next_frame = self.next_frame.wrapping_add(1) & 15;
                consecutive
            }
            _ => return Err(Error::Parse(elm::Error::Frame)),
        };
        self.payload
            .extend_from_slice(chunk)
            .map_err(|_capacity| Error::Overflow)?;
        if self.payload.len() == self.total {
            self.response = Some(
                match read.request.reply(&self.payload).map_err(|_mismatch| Error::Reply)? {
                    Reply::Positive(bytes) => {
                        if bytes.len() != usize::from(read.width) {
                            return Err(Error::Length);
                        }
                        Response::Diagnostic(mem::take(&mut self.payload))
                    }
                    Reply::Negative(&[_, _, code]) => Response::Negative(code),
                    Reply::Pending => {
                        let active = self.active.as_mut().ok_or(Error::Unexpected)?;
                        active.pending_count = active
                            .pending_count
                            .checked_add(1)
                            .filter(|count| *count <= 3)
                            .ok_or(Error::Reply)?;
                        Response::Pending
                    }
                },
            );
        }
        Ok(())
    }
}

/// Returns ASCII bytes for `command` with final CR; synthetic reads reuse read-only
/// request PCI/service/identifier encoding at 0x7E0 and output uppercase hex with padding.
///
/// # Errors
///
/// Return `Length` for invalid request framing or `Overflow` if the 32-byte command buffer cannot fit the CR-terminated
/// request.
///
/// All initialization strings and a big-endian DID are compared byte for byte in
/// [`exact_commands_preserve_order_and_width_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
fn encode(command: Command) -> Result<Vec<u8, 32>, Error> {
    let mut bytes = Vec::new();
    let text: &[u8] = match command {
        Command::Identity => b"ATI",
        Command::Initialize(init) => {
            match init {
                Init::EchoOff => b"ATE0",
                Init::LinefeedsOff => b"ATL0",
                Init::SpacesOn => b"ATS1",
                Init::HeadersOn => b"ATH1",
                Init::DlcOn => b"ATD1",
                Init::MemoryOff => b"ATM0",
                Init::Can11Bit500K => b"ATSP6",
                Init::NormalAddressing => b"ATCEA",
                Init::RawCan => b"ATCAF0",
                Init::AutomaticFlowControl => b"ATCFC1",
                Init::EngineHeader => b"ATSH7E0",
                Init::EngineFilter => b"ATCRA7E8",
            }
        }
        Command::Read(read) => {
            // Reuse the established read-only PCI/service/identifier encoding.
            let frame = read.request.frame(0x7E0).map_err(|_invalid_frame| Error::Length)?;
            for byte in frame.data() {
                for digit in [byte >> 4_u32, byte & 15] {
                    let ascii = b"0123456789ABCDEF".get(usize::from(digit)).ok_or(Error::Length)?;
                    bytes.push(*ascii).map_err(|_capacity| Error::Overflow)?;
                }
            }
            b""
        }
    };
    bytes.extend_from_slice(text).map_err(|_capacity| Error::Overflow)?;
    bytes.push(b'\r').map_err(|_capacity| Error::Overflow)?;
    Ok(bytes)
}

impl fmt::Debug for Session {
    /// Report session progress without exposing transport data or device identities.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// The last sequence is visible without the identity text in
    /// [`prompt_at_transaction_limit_is_admitted_once`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Session")
            .field("connected", &self.connected)
            .field("initialized", &self.initialized)
            .field("sequence", &self.sequence)
            .field("last_ms", &self.last_ms)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "../../../dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;
#[cfg(test)]
#[path = "../../../dashboard-config/tests/support/rejected.rs"]
pub mod fixture_rejections;

#[cfg(test)]
/// Synthetic protocol/state regressions; never connect to an adapter or publish vehicle data.
mod tests {
    extern crate alloc;
    use core::fmt::Write as _;

    use self::alloc::format;
    use self::alloc::string::String;
    use super::fixture_checks::{Checked as _, check, check_eq};
    use super::fixture_rejections::Rejected as _;
    use super::*;
    use crate::diagnostics::obd::{self, Decoded};
    use crate::samples::Quantity;

    /// Returns a synthetic session at epoch one after all twelve OK/prompt replies and
    /// its last ingress sequence.
    ///
    /// # Errors
    ///
    /// Return a failed initialization, sequence overflow or missing acknowledgment.
    fn initialized() -> Result<(Session, u64), String> {
        let mut session = Session::new(Mode::SyntheticPeer);
        session.connect(1, 0).checked()?;
        let mut sequence = 0_u64;
        for init in INITIALIZATION {
            let tx = session.begin(Command::Initialize(init), 0, 500).checked()?;
            session.sent(tx.token, 0).checked()?;
            sequence = sequence.checked_add(1).checked()?;
            check_eq!(
                session.notify(1, sequence, b"OK\r>", 0).checked()?.checked()?.response,
                Response::Ok
            );
        }
        Ok((session, sequence))
    }
    /// Starts synthetic PID05 in initialized `session` at 1 ms and acknowledges TX at
    /// 2 ms. Checks the encoded frame and the identity still awaiting a reply.
    ///
    /// # Errors
    ///
    /// Return any rejected request, changed payload or unexpected token state.
    fn coolant(session: &mut Session) -> Result<(), String> {
        let tx = session
            .begin(Command::Read(QualifiedRead::synthetic_obd(5).checked()?), 1, 500)
            .checked()?;
        check_eq!(tx.bytes.as_slice(), b"0201050000000000\r");
        session.sent(tx.token, 2).checked()?;
        check_eq!(
            session.active.as_ref().map(|active| (active.token, active.sent)),
            Some((tx.token, true)),
            "acknowledged request must remain active until the prompt"
        );
        Ok(())
    }

    /// Compare synthetic admission and the real bounded decoder for every PID and DLC-sized prefix.
    ///
    /// # Errors
    ///
    /// Return a diagnostic for a widened read scope, wrong reply width or changed error precedence.
    #[test]
    fn synthetic_reads_match_only_the_reviewed_payloads() -> Result<(), String> {
        for pid in u8::MIN..=u8::MAX {
            let expected = match pid {
                0 | 0x20 | 0x40 => Some(4_u8),
                5 | 0x0F | 0x5C => Some(1_u8),
                0x42 => Some(2_u8),
                _ => None,
            };
            let admitted = QualifiedRead::synthetic_obd(pid);
            check_eq!(admitted.map(|read| read.width), expected.ok_or(Error::Unqualified));
            for len in 0_u8..=8 {
                let bytes = [0xAA; 8];
                let data = bytes.get(..usize::from(len)).checked()?;
                let outcome = obd::decode(pid, data);
                match expected {
                    None => check_eq!(outcome, Err(obd::DecodeError::UnqualifiedPid)),
                    Some(required) if len == required => {
                        check_eq!(admitted.checked()?.request(), Request::Obd(pid));
                        match outcome.checked()? {
                            Decoded::Quantity(value) => {
                                check!(value.value().is_finite());
                            }
                            Decoded::Supported { base, bits } => {
                                check_eq!(base, pid);
                                check_eq!(bits, 0xAAAA_AAAA);
                            }
                        }
                    }
                    Some(_) => check_eq!(outcome, Err(obd::DecodeError::Length)),
                }
            }
        }
        Ok(())
    }

    /// Return success when all twelve initialization commands and the largest DID fit the wire contract.
    ///
    /// # Errors
    ///
    /// Return encoding, step-order, token or exact-byte mismatches.
    #[test]
    fn exact_commands_preserve_order_and_width_limits() -> Result<(), String> {
        let expected = [
            b"ATE0\r".as_slice(),
            b"ATL0\r",
            b"ATS1\r",
            b"ATH1\r",
            b"ATD1\r",
            b"ATM0\r",
            b"ATSP6\r",
            b"ATCEA\r",
            b"ATCAF0\r",
            b"ATCFC1\r",
            b"ATSH7E0\r",
            b"ATCRA7E8\r",
        ];
        check_eq!(INITIALIZATION.len(), expected.len());
        let mut session = Session::new(Mode::SyntheticPeer);
        session.connect(1, 0).checked()?;
        for ((sequence, init), text) in (1_u64..).zip(INITIALIZATION).zip(expected) {
            check_eq!(session.next_initialization(), Some(init));
            let command = session.begin(Command::Initialize(init), sequence, 100).checked()?;
            check_eq!(command.bytes.as_slice(), text);
            session.sent(command.token, sequence).checked()?;
            check_eq!(session.sent(command.token, u64::MAX), Err(Error::Token));
            let result = session.notify(1, sequence, b"OK\r>", sequence).checked()?.checked()?;
            check_eq!(result.token, command.token);
            check_eq!(result.response, Response::Ok);
        }
        check_eq!(session.next_initialization(), None);
        check_eq!(QualifiedRead::synthetic_did(0xABCD, 0), Err(Error::Length));
        check_eq!(QualifiedRead::synthetic_did(0xABCD, 62), Err(Error::Length));
        let read = QualifiedRead::synthetic_did(0xABCD, 61).checked()?;
        let command = session.begin(Command::Read(read), 13, MAX_DEADLINE_MS).checked()?;
        check_eq!(command.bytes.as_slice(), b"0322ABCD00000000\r");
        Ok(())
    }

    /// Return success for exactly 1024 received bytes and reject the first byte over budget.
    ///
    /// # Errors
    ///
    /// Return a lost prompt, exposed identity in debug output, wrong bound or invalid connection state.
    #[test]
    fn prompt_at_transaction_limit_is_admitted_once() -> Result<(), String> {
        for extra in [false, true] {
            let mut session = Session::new(Mode::AdapterOnly);
            session.connect(1, 0).checked()?;
            let command = session.begin(Command::Identity, 0, 500).checked()?;
            session.sent(command.token, 1).checked()?;
            for sequence in 1_u64..=4 {
                check_eq!(session.notify(1, sequence, &[b'\r'; 244], 2), Ok(None));
            }
            let mut tail = [b'\n'; 49];
            tail.get_mut(..12).checked()?.copy_from_slice(b"ELM327 v2.3\r");
            *tail.get_mut(47).checked()? = b'>';
            let reply = if extra {
                tail.as_slice()
            } else {
                tail.get(..48).checked()?
            };
            let result = session.notify(1, 5, reply, 3);
            if extra {
                check_eq!(result, Err(Error::Overflow));
                check!(!session.connected());
            } else {
                let done = result.checked()?.checked()?;
                check_eq!(done.token, command.token);
                check!(matches!(done.response, Response::Identity(identity) if identity.as_slice() == b"ELM327 v2.3"));
                check!(session.connected());
            }
            check!(!session.busy());
            let diagnostic = format!("{session:?}");
            check!(diagnostic.contains("sequence: 5"));
            check!(!diagnostic.contains("ELM327"));
        }
        Ok(())
    }

    /// Return success when a declared single, first or consecutive frame is too short to publish.
    ///
    /// # Errors
    ///
    /// Return unexpected error classification, an accepted partial reply or a reusable connection.
    #[test]
    fn truncated_pci_chunks_retire_the_session() -> Result<(), String> {
        for wire in [
            b"7E8 3 03 41 05\r>".as_slice(),
            b"7E8 7 10 0A 62 12 34 01 02\r>",
            b"7E8 8 10 0A 62 12 34 01 02 03\r7E8 4 21 04 05 06\r>",
        ] {
            let (mut session, sequence) = initialized()?;
            let read = QualifiedRead::synthetic_did(0x1234, 7).checked()?;
            let command = session.begin(Command::Read(read), 1, 100).checked()?;
            session.sent(command.token, 2).checked()?;
            check_eq!(
                session.notify(1, sequence.checked_add(1).checked()?, wire, 3),
                Err(Error::Length)
            );
            check!(!session.connected() && !session.busy());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after checking every notification split preserves final-prompt timing
    /// and exact PID/source decoding.
    ///
    /// # Errors
    ///
    /// Return a failure on premature publication or changed payload.
    fn every_notification_split_requires_final_prompt_and_exact_source() -> Result<(), String> {
        let reply = b"7E8 8 03 41 05 82 00 00 00 00\r\n>";
        for split in 1..reply.len() {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            check_eq!(
                session
                    .notify(1, seq.checked_add(1).checked()?, reply.get(..split).checked()?, 10)
                    .checked()?,
                None
            );
            let done = session
                .notify(1, seq.checked_add(2).checked()?, reply.get(split..).checked()?, 20)
                .checked()?
                .checked()?;
            check_eq!(done.completed_ms, 20);
            check_eq!(done.started_ms, 1);
            let Response::Diagnostic(data) = done.response else {
                return Err("missing coolant response".into());
            };
            check_eq!(data.as_slice(), &[0x41, 5, 130]);
            check_eq!(
                obd::decode(5, data.get(2..).checked()?).checked()?,
                Decoded::Quantity(Quantity::CoolantC(90.0))
            );
        }
        Ok(())
    }

    #[test]
    /// Returns unit after rejecting OBD/DID reads in adapter-only mode while admitting
    /// ATI with one echo.
    ///
    /// # Errors
    ///
    /// Return a failure if a synthetic fixture gains real-adapter read authority.
    fn real_adapter_cannot_transmit_any_ecu_request() -> Result<(), String> {
        let mut session = Session::new(Mode::AdapterOnly);
        session.connect(1, 0).checked()?;
        for request in [
            QualifiedRead::synthetic_obd(0).checked()?,
            QualifiedRead::synthetic_did(0x11CD, 1).checked()?,
        ] {
            check_eq!(
                session.begin(Command::Read(request), 0, 500).rejected()?,
                Error::Unqualified
            );
        }
        let tx = session.begin(Command::Identity, 0, 500).checked()?;
        session.sent(tx.token, 0).checked()?;
        let done = session.notify(1, 1, b"ATI\rELM327 v2.3\r>", 10).checked()?.checked()?;
        check!(matches!(done.response, Response::Identity(_)));
        Ok(())
    }

    #[test]
    /// Returns unit after checking timeout/loss/disconnect/reversal invalidation, newer-epoch
    /// recovery and terminal clock failure.
    ///
    /// # Errors
    ///
    /// Return a failure if stale callbacks mutate a new session.
    fn timeout_loss_disconnect_and_clock_regression_invalidate() -> Result<(), String> {
        for failure in 0_u8..4 {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            match failure {
                0 => {
                    check_eq!(session.tick(501), Err(Error::Timeout));
                }
                1 => {
                    check_eq!(
                        session.notify(1, seq.checked_add(2).checked()?, b"OK\r>", 10),
                        Err(Error::NotificationLoss)
                    );
                }
                2 => session.invalidate(),
                _ => {
                    check_eq!(session.tick(1), Err(Error::Clock));
                }
            }
            check!(!session.connected());
            check!(
                session
                    .notify(1, seq.checked_add(3).checked()?, b"7E8 4 03 41 05 82\r>", 502)
                    .is_err()
            );
            check!(session.begin(Command::Identity, 503, 500).is_err());
            if failure == 3 {
                check_eq!(session.connect(2, 504), Err(Error::Clock));
                continue;
            }
            check_eq!(session.connect(1, 504), Err(Error::Epoch));
            session.connect(2, 504).checked()?;
            check_eq!(session.notify(1, 1, b"bad", 0), Err(Error::Epoch));
            check!(session.connected());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after rejecting wrong CAN/PID/width, unexpected echoes, post-prompt
    /// data and incomplete multiframes.
    ///
    /// # Errors
    ///
    /// Return a failure if malformed evidence completes a sample.
    fn malformed_foreign_echo_and_post_prompt_bytes_never_publish() -> Result<(), String> {
        for reply in [
            b"7E9 4 03 41 05 82\r>".as_slice(),
            b"7E8 4 03 41 0F 82\r>",
            b"7E8 5 04 41 05 82 01\r>",
            b"0105\r>",
            b"7E8 4 03 41 05 82\r>garbage",
            b"7E8 4 03 41 05 82\r>>",
            b"7E8 8 10 0A 62 12 34 01 02 03\r>",
        ] {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            check!(
                session.notify(1, seq.checked_add(1).checked()?, reply, 10).is_err(),
                "{reply:?}"
            );
            check!(!session.connected());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after classifying no-data, CAN-error, negative and pending outcomes
    /// while invalidating their sessions.
    ///
    /// # Errors
    ///
    /// Return a failure if any becomes a successful sample.
    fn no_data_errors_and_negative_responses_are_not_samples() -> Result<(), String> {
        for (reply, expected) in [
            (b"NO DATA\r>".as_slice(), Response::NoData),
            (b"CAN ERROR\r>", Response::AdapterError(AdapterError::Can)),
            (b"7E8 4 03 7F 01 22\r>", Response::Negative(0x22)),
            (b"7E8 4 03 7F 01 78\r>", Response::Pending),
        ] {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            check_eq!(
                session
                    .notify(1, seq.checked_add(1).checked()?, reply, 10)
                    .checked()?
                    .checked()?
                    .response,
                expected
            );
            check!(!session.connected());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after reassembling a synthetic DID first/consecutive-frame pair
    /// with exact request and reply bytes.
    ///
    /// # Errors
    ///
    /// Return a failure on PCI/padding or payload drift.
    fn raw_multiframe_reassembles_with_adapter_owned_flow_control() -> Result<(), String> {
        let (mut session, seq) = initialized()?;
        let tx = session
            .begin(
                Command::Read(QualifiedRead::synthetic_did(0x1234, 7).checked()?),
                1,
                500,
            )
            .checked()?;
        check_eq!(tx.bytes.as_slice(), b"0322123400000000\r");
        session.sent(tx.token, 2).checked()?;
        check_eq!(
            session
                .notify(1, seq.checked_add(1).checked()?, b"7E8 8 10 0A 62 12 34 01 02 03\r", 10)
                .checked()?,
            None
        );
        let done = session
            .notify(
                1,
                seq.checked_add(2).checked()?,
                b"7E8 8 21 04 05 06 07 00 00 00\r>",
                20,
            )
            .checked()?
            .checked()?;
        let Response::Diagnostic(data) = done.response else {
            return Err("missing multiframe response".into());
        };
        check_eq!(data.as_slice(), &[0x62, 0x12, 0x34, 1, 2, 3, 4, 5, 6, 7]);
        Ok(())
    }

    #[test]
    /// Returns unit after accepting pending then final response before the original
    /// deadline and rejecting equality.
    ///
    /// # Errors
    ///
    /// Return a failure if pending extends the transaction budget.
    fn pending_can_precede_final_reply_but_never_extend_total_budget() -> Result<(), String> {
        let (mut timely, timely_seq) = initialized()?;
        coolant(&mut timely)?;
        check_eq!(
            timely
                .notify(1, timely_seq.checked_add(1).checked()?, b"7E8 4 03 7F 01 78\r", 400)
                .checked()?,
            None
        );
        let done = timely
            .notify(1, timely_seq.checked_add(2).checked()?, b"7E8 4 03 41 05 82\r>", 500)
            .checked()?
            .checked()?;
        check!(matches!(done.response, Response::Diagnostic(_)));
        let (mut late, late_seq) = initialized()?;
        coolant(&mut late)?;
        check_eq!(
            late.notify(1, late_seq.checked_add(1).checked()?, b"7E8 4 03 7F 01 78\r", 400),
            Ok(None),
            "pending reply must wait for a prompt"
        );
        check_eq!(
            late.notify(1, late_seq.checked_add(2).checked()?, b"7E8 4 03 41 05 82\r>", 501),
            Err(Error::Timeout)
        );
        Ok(())
    }

    #[test]
    /// Checks that stale TX tokens and notification epochs cannot advance a new request's clock.
    ///
    /// # Errors
    /// Returns a protocol error if either valid transaction fails or a prompt leaves it incomplete.
    ///
    /// Stale work and any changes to completion identity or payload also fail this test.
    fn old_tx_tokens_and_notification_epochs_cannot_mutate_new_request() -> Result<(), String> {
        let (mut session, seq) = initialized()?;
        coolant(&mut session)?;
        let original = session.active.as_ref().map(|active| active.token);
        check!(
            matches!(session.begin(Command::Identity, 3, 500), Err(Error::Busy)),
            "coolant request is still active"
        );
        let first = session
            .notify(1, seq.checked_add(1).checked()?, b"7E8 4 03 41 05 82\r>", 10)
            .checked()?
            .checked()?;
        check_eq!(
            Some(first.token),
            original,
            "completion must identify the coolant request"
        );
        check!(
            matches!(first.response, Response::Diagnostic(data) if data.as_slice() == [0x41, 5, 0x82]),
            "expected the synthetic PID05 reply"
        );
        let next = session.begin(Command::Identity, 11, 500).checked()?;
        check_eq!(session.sent(first.token, 900), Err(Error::Token));
        check_eq!(session.notify(2, 1, b"bad", 900), Err(Error::Epoch));
        session.sent(next.token, 12).checked()?;
        let identity = session
            .notify(1, seq.checked_add(2).checked()?, b"ELM327 v2.3\r>", 13)
            .checked()?
            .checked()?;
        check_eq!(identity.token, next.token, "identity reply belongs to the new request");
        check!(
            matches!(identity.response, Response::Identity(line) if line.as_slice() == b"ELM327 v2.3"),
            "expected the adapter identity"
        );
        Ok(())
    }

    #[test]
    /// Returns unit after forcing serial/deadline/sequence exhaustion and checking terminal
    /// rejection.
    ///
    /// # Errors
    ///
    /// Return a failure if an identity or absolute deadline can wrap into valid work.
    fn checked_identity_and_time_exhaustion_remain_terminal() -> Result<(), String> {
        let mut serial = Session::new(Mode::AdapterOnly);
        serial.connect(1, 0).checked()?;
        serial.serial = u64::MAX;
        check_eq!(serial.begin(Command::Identity, 0, 1).rejected()?, Error::Exhausted);
        check_eq!(serial.connect(2, 1), Err(Error::Exhausted));
        let mut deadline = Session::new(Mode::AdapterOnly);
        deadline.connect(1, u64::MAX - 1).checked()?;
        check_eq!(
            deadline.begin(Command::Identity, u64::MAX - 1, 2).rejected()?,
            Error::Exhausted
        );
        let mut ingress = Session::new(Mode::AdapterOnly);
        ingress.connect(1, 0).checked()?;
        ingress.sequence = u64::MAX;
        check_eq!(ingress.notify(1, 0, b"", 0), Err(Error::Exhausted));
        Ok(())
    }

    #[test]
    /// Returns unit after injecting an ingress sequence gap at every reply split.
    ///
    /// # Errors
    ///
    /// Return a failure if any partial reply survives loss to become a completion.
    fn lost_notification_at_every_split_cannot_complete() -> Result<(), String> {
        let reply = b"7E8 4 03 41 05 82\r>";
        for split in 0..reply.len() {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            check_eq!(
                session.notify(1, seq.checked_add(1).checked()?, reply.get(..split).checked()?, 3),
                Ok(None),
                "prefix of {split} bytes lacks the prompt"
            );
            check_eq!(
                session.notify(1, seq.checked_add(3).checked()?, reply.get(split..).checked()?, 4),
                Err(Error::NotificationLoss)
            );
            check!(!session.connected());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after checking line, notification and cumulative transaction caps,
    /// including whitespace-only input.
    ///
    /// # Errors
    ///
    /// Return a failure if excess work leaves the session connected.
    fn bounded_notification_line_and_transaction_work() -> Result<(), String> {
        for bytes in [&[b'A'; 65][..], &[b'\r'; MAX_NOTIFICATION + 1][..]] {
            let (mut session, seq) = initialized()?;
            coolant(&mut session)?;
            check!(session.notify(1, seq.checked_add(1).checked()?, bytes, 10).is_err());
            check!(!session.connected());
        }
        let (mut session, seq) = initialized()?;
        coolant(&mut session)?;
        for index in 1_u64..=4 {
            check_eq!(
                session.notify(1, seq.checked_add(index).checked()?, &[b'\r'; 244], 10),
                Ok(None),
                "blank lines in notification {index} must not complete a request"
            );
        }
        check_eq!(
            session.notify(1, seq.checked_add(5).checked()?, &[b'\r'; 49], 10),
            Err(Error::Overflow)
        );
        Ok(())
    }

    #[test]
    /// Returns unit after reassembling every synthetic positive width 1..=61 under
    /// seventeen deterministic fragmentations.
    ///
    /// # Errors
    ///
    /// Return a failure on early prompt or payload mismatch.
    fn all_bounded_payload_lengths_and_seeded_fragmentations() -> Result<(), String> {
        for width in 1..=61 {
            let mut payload = Vec::<u8, 64>::new();
            payload.extend_from_slice(&[0x62, 0x12, 0x34]).checked()?;
            for value in 0..width {
                payload.push(value).checked()?;
            }
            let mut wire = heapless::String::<512>::new();
            if payload.len() <= 7 {
                write!(wire, "7E8 8 {:02X}", payload.len()).checked()?;
                for byte in &payload {
                    write!(wire, " {byte:02X}").checked()?;
                }
                for _ in payload.len().checked_add(1).checked()?..8 {
                    write!(wire, " 00").checked()?;
                }
                write!(wire, "\r").checked()?;
            } else {
                write!(wire, "7E8 8 10 {:02X}", payload.len()).checked()?;
                for byte in payload.get(..6).checked()? {
                    write!(wire, " {byte:02X}").checked()?;
                }
                write!(wire, "\r").checked()?;
                for (index, chunk) in payload.get(6..).checked()?.chunks(7).enumerate() {
                    write!(wire, "7E8 8 {:02X}", 0x21_usize.checked_add(index).checked()?).checked()?;
                    for byte in chunk {
                        write!(wire, " {byte:02X}").checked()?;
                    }
                    for _ in chunk.len().checked_add(1).checked()?..8 {
                        write!(wire, " 00").checked()?;
                    }
                    write!(wire, "\r").checked()?;
                }
            }
            write!(wire, ">").checked()?;
            for seed in 1..=17_u32 {
                let (mut session, mut sequence) = initialized()?;
                let tx = session
                    .begin(
                        Command::Read(QualifiedRead::synthetic_did(0x1234, width).checked()?),
                        1,
                        500,
                    )
                    .checked()?;
                session.sent(tx.token, 1).checked()?;
                let mut offset = 0_usize;
                let mut random = seed;
                let mut complete = None;
                while offset < wire.len() {
                    random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let size = usize::try_from(random)
                        .checked()?
                        .checked_rem(23)
                        .checked()?
                        .checked_add(1)
                        .checked()?;
                    let end = offset.checked_add(size).checked()?.min(wire.len());
                    sequence = sequence.checked_add(1).checked()?;
                    complete = session
                        .notify(1, sequence, wire.as_bytes().get(offset..end).checked()?, 2)
                        .checked()?;
                    if end != wire.len() {
                        check_eq!(complete, None);
                    }
                    offset = end;
                }
                check_eq!(complete.checked()?.response, Response::Diagnostic(payload.clone()));
            }
        }
        Ok(())
    }

    #[test]
    /// Returns unit after rejecting oversized, missing-first, bad-sequence and duplicate
    /// ISO-TP frames.
    ///
    /// # Errors
    ///
    /// Return a failure if any invalid assembly leaves the session connected.
    fn incomplete_duplicate_bad_sequence_and_oversize_multiframes_fail_closed() -> Result<(), String> {
        for reply in [
            b"7E8 8 10 41 62 12 34 01 02 03\r>".as_slice(),
            b"7E8 8 10 0A 62 12 34 01 02 03\r7E8 8 22 04 05 06 07 00 00 00\r>",
            b"7E8 8 10 0A 62 12 34 01 02 03\r7E8 8 10 0A 62 12 34 01 02 03\r>",
            b"7E8 8 21 04 05 06 07 00 00 00\r>",
            b"7E8 8 10 0A 62 12 34 01 02 03\r7E8 8 21 04 05 06 07 00 00 00\r7E8 8 21 04 05 06 07 00 00 00\r>",
        ] {
            let (mut session, seq) = initialized()?;
            let tx = session
                .begin(
                    Command::Read(QualifiedRead::synthetic_did(0x1234, 7).checked()?),
                    1,
                    500,
                )
                .checked()?;
            session.sent(tx.token, 2).checked()?;
            check!(session.notify(1, seq.checked_add(1).checked()?, reply, 10).is_err());
            check!(!session.connected());
        }
        Ok(())
    }

    #[test]
    /// Returns unit after checking initialization order/read gating, adapter rejection
    /// and the fourth pending response.
    ///
    /// # Errors
    ///
    /// Return a failure if failures can retain an active epoch.
    fn initialization_failure_and_four_pending_replies_close_epoch() -> Result<(), String> {
        let mut setup = Session::new(Mode::SyntheticPeer);
        setup.connect(1, 0).checked()?;
        check_eq!(
            setup
                .begin(Command::Initialize(Init::EngineHeader), 0, 500)
                .rejected()?,
            Error::Initialization
        );
        check_eq!(
            setup
                .begin(Command::Read(QualifiedRead::synthetic_obd(5).checked()?), 0, 500)
                .rejected()?,
            Error::Initialization
        );
        let tx = setup.begin(Command::Initialize(Init::EchoOff), 0, 500).checked()?;
        setup.sent(tx.token, 0).checked()?;
        check!(matches!(
            setup.notify(1, 1, b"?\r>", 0).checked()?.checked()?.response,
            Response::AdapterError(_)
        ));
        check!(!setup.connected());
        let (mut initialized_peer, initialized_peer_seq) = initialized()?;
        coolant(&mut initialized_peer)?;
        for index in 1_u64..=3 {
            check_eq!(
                initialized_peer.notify(
                    1,
                    initialized_peer_seq.checked_add(index).checked()?,
                    b"7E8 4 03 7F 01 78\r",
                    10
                ),
                Ok(None)
            );
        }
        check_eq!(
            initialized_peer.notify(
                1,
                initialized_peer_seq.checked_add(4).checked()?,
                b"7E8 4 03 7F 01 78\r",
                10
            ),
            Err(Error::Reply)
        );
        check!(
            !initialized_peer.connected(),
            "fourth pending response retires the epoch"
        );
        check!(!initialized_peer.busy(), "no outstanding request survives retirement");
        Ok(())
    }

    #[test]
    /// Returns unit after accepting one exact echo, rejecting duplicates and rejecting
    /// notifications before TX acknowledgment.
    ///
    /// # Errors
    ///
    /// Return a failure if owner queue discipline is bypassed.
    fn echoes_are_consumed_once_and_early_notifications_require_owner_queue() -> Result<(), String> {
        let (mut echoed, echoed_seq) = initialized()?;
        coolant(&mut echoed)?;
        check!(
            echoed
                .notify(
                    1,
                    echoed_seq.checked_add(1).checked()?,
                    b"0201050000000000\r7E8 4 03 41 05 82\r>",
                    10
                )
                .checked()?
                .is_some()
        );
        let (mut duplicate, duplicate_seq) = initialized()?;
        coolant(&mut duplicate)?;
        check_eq!(
            duplicate.notify(
                1,
                duplicate_seq.checked_add(1).checked()?,
                b"0201050000000000\r0201050000000000\r",
                10
            ),
            Err(Error::Unexpected)
        );
        let mut early = Session::new(Mode::AdapterOnly);
        early.connect(1, 0).checked()?;
        let tx = early.begin(Command::Identity, 0, 100).checked()?;
        check_eq!(tx.bytes.as_slice(), b"ATI\r", "identity TX is awaiting acknowledgment");
        check_eq!(early.notify(1, 1, b"ELM327 v2.3\r>", 1), Err(Error::Unexpected));
        Ok(())
    }

    #[test]
    /// Returns unit after completing at the final ingress sequence and rejecting another
    /// transmission.
    ///
    /// # Errors
    ///
    /// Return a failure if next-command admission permits sequence reuse.
    fn notification_counter_exhaustion_blocks_next_transmission() -> Result<(), String> {
        let mut session = Session::new(Mode::AdapterOnly);
        session.connect(1, 0).checked()?;
        session.sequence = u64::MAX - 1;
        let tx = session.begin(Command::Identity, 0, 100).checked()?;
        session.sent(tx.token, 0).checked()?;
        let reply = session.notify(1, u64::MAX, b"ELM327 v2.3\r>", 1);
        check!(
            matches!(
                reply,
                Ok(Some(Completion { token, response: Response::Identity(line), command:Command::Identity, mode:Mode::AdapterOnly,started_ms:0,completed_ms:1 }))
                    if token == tx.token && line.as_slice() == b"ELM327 v2.3"
            ),
            "the last sequence must still deliver its complete identity"
        );
        check_eq!(session.begin(Command::Identity, 2, 100).rejected()?, Error::Exhausted);
        Ok(())
    }

    #[test]
    /// Returns unit after checking big-endian millivolt decoding and exact negative reply
    /// service/width.
    ///
    /// # Errors
    ///
    /// Return a failure on byte-order drift or accepting malformed negative evidence.
    fn voltage_preserves_big_endian_millivolts_and_negative_width_is_exact() -> Result<(), String> {
        let (mut voltage, voltage_seq) = initialized()?;
        let tx = voltage
            .begin(Command::Read(QualifiedRead::synthetic_obd(0x42).checked()?), 1, 500)
            .checked()?;
        check_eq!(tx.bytes.as_slice(), b"0201420000000000\r");
        voltage.sent(tx.token, 2).checked()?;
        let done = voltage
            .notify(
                1,
                voltage_seq.checked_add(1).checked()?,
                b"7E8 8 04 41 42 35 E8 00 00 00\r>",
                3,
            )
            .checked()?
            .checked()?;
        let Response::Diagnostic(data) = done.response else {
            return Err("missing voltage response".into());
        };
        check_eq!(
            obd::decode(0x42, data.get(2..).checked()?).checked()?,
            Decoded::Quantity(Quantity::ModuleVolts(13.8))
        );
        for bytes in [b"7E8 4 03 7F 22 78\r>".as_slice(), b"7E8 5 04 7F 01 78 00\r>"] {
            let (mut malformed, malformed_seq) = initialized()?;
            coolant(&mut malformed)?;
            check_eq!(
                malformed.notify(1, malformed_seq.checked_add(1).checked()?, bytes, 3),
                Err(Error::Reply)
            );
        }
        Ok(())
    }
}
