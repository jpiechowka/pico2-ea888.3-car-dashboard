//! Explicit one-shot engine collection over fixed raw CAN; this module performs no I/O.
//!
//! The owner confirms collection, reserves evidence, and validates each affine permit
//! immediately before submission. Raw protocol00, 7E0/7E8 and host-owned ISO-TP are
//! fixed. Adapter firmware behavior and physical CAN metadata remain external trust
//! boundaries. One envelope per receive call is supported, including fragmented
//! envelopes across calls; coalesced envelopes deliberately fail closed.
//! Framing follows the pinned [CANyonero constructors](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/libCANyonero/Protocol.cpp#L295-L339).
//!
//! # Examples
//!
//! Replay a completed local voltage query and a synthetic 13,800 mV reply.
//!
//! ```rust
//! use dashboard_core::ble::canyonero::Epoch;
//! use dashboard_core::ble::canyonero::collection::{Error, Event, Session};
//! let epoch = Epoch {
//!     connection: 1,
//!     operation: 2,
//!     maintenance: 0,
//! };
//! let mut session = Session::new();
//! assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
//! let request = session
//!     .next_request(epoch, 1, true)
//!     .and_then(|permit| permit.ok_or(Error::State));
//! let token = request.map(|permit| permit.token());
//! assert_eq!(
//!     token.and_then(|key| session.mark_attempt(key, 2)),
//!     Ok(()),
//!     "record submission attempt"
//! );
//! assert_eq!(
//!     token.and_then(|key| session.sent(key, 3)),
//!     Ok(()),
//!     "local completion"
//! );
//! assert_eq!(
//!     session.receive(epoch, 4, &[0x1F, 0x92, 0, 2, 0x35, 0xE8]),
//!     Ok(Event::Voltage(13_800)),
//!     "big-endian millivolts"
//! );
//! assert!(session.ready_for_request(), "permit available");
//! ```

use core::fmt;

use super::reads::{ReadId, Reply};
use super::{Epoch, append_prefix};
use crate::diagnostics::CanFrame;
use crate::diagnostics::isotp::{IsoTpRx, RxEventRef};

/// Whole collection allowance in milliseconds, never extended by responses.
const RUN_MS: u64 = 80_000;
/// Local submission and ordinary command allowance in milliseconds from permit issue.
const STEP_MS: u64 = 2_000;
/// Raw CAN OPEN reply allowance in milliseconds from the same permit, including submission.
const OPEN_MS: u64 = 5_000;
/// Maximum common envelope bytes, including its four-byte header.
const WIRE_MAX: usize = 245;

/// Returns whether `frame` is the exact [channelClosed reply](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/libCANyonero/include/Protocol.hpp#L186-L187)
/// with this attempt's fresh `handle`. Missing handles and trailing bytes fail closed.
pub(crate) fn matches_close(
    frame: &[u8],
    handle: Option<u8>,
) -> bool {
    matches!(frame, [0x1F, 0xB1, 0, 1, channel] if Some(*channel) == handle)
}

/// One statically selected command; remote values cannot create a new variant.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Command, Error, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// assert_eq!(
///     request.map(|permit| permit.bytes().len()),
///     Ok(4),
///     "one header without body"
/// );
/// assert_eq!(
///     session.submission().map(|item| item.command),
///     Some(Command::Voltage),
///     "voltage query first"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Adapter-reported supply query, not ECU voltage.
    Voltage,
    /// Raw CAN00, classical500k, zero separation nibbles.
    Open,
    /// Exact7E0/7E8/7FF arbitration, zero extensions.
    Arbitration,
    /// One compiled service22 entry.
    Read(
        /// Closed manifest identity; never an arbitrary DID.
        ReadId,
    ),
    /// Correlated receive CTS only, block4/STmin5ms/zero padding.
    FlowControl(
        /// Outstanding manifest read whose correlated FF/block authorized this CTS.
        ReadId,
    ),
    /// Close only this attempt's freshly returned handle after an unambiguous result.
    Close,
}

/// First terminal failure. None of these grants cleanup-command or retry authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(
///     session.start(epoch, 0, false),
///     Err(Error::Capacity),
///     "missing reservation"
/// );
/// assert!(session.finished(), "no further commands");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Wrong operation identity; rejected without mutating the live owner.
    Stale,
    /// Operation or completion arrived in an incompatible state.
    State,
    /// Evidence reservation was unavailable before outbound admission.
    Capacity,
    /// Monotonic time moved backwards or deadline addition overflowed.
    Clock,
    /// An immutable stage, ISO-TP or total deadline expired.
    Timeout,
    /// Explicit cancellation. Older captures also used this for transport failure.
    Cancelled,
    /// Connection, controller or credit failure. No application replay is permitted.
    Transport,
    /// Malformed envelope, suffix, unsupported type or unmatched response.
    Frame,
    /// Original adapter negative type, with bounded raw envelope retained.
    Remote(
        /// Exact E0..E5/EF type byte, without inferred ECU semantics.
        u8,
    ),
    /// Unmatched CAN identity, malformed ISO-TP, unsafe first-frame prefix or sequence.
    Diagnostic,
    /// More than three pending responses arrived within the same fixed deadline.
    PendingLimit,
}

/// Local submission evidence; no variant proves adapter processing or CAN acceptance.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, SendState, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// let token = request.map(|permit| permit.token());
/// assert_eq!(
///     token.and_then(|key| session.mark_attempt(key, 2)),
///     Ok(()),
///     "record submission attempt"
/// );
/// assert_eq!(
///     session.submission().map(|item| item.state),
///     Some(SendState::InFlightUnknown),
///     "delivery unknown until completion"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendState {
    /// Permit exists but its writer has not started submission.
    NotAttempted,
    /// Submission began; cancellation/error may leave partial or complete wire effects.
    InFlightUnknown,
    /// The complete application SDU was submitted locally.
    LocallyComplete,
}

/// Small retained evidence for the latest issued command, independent of later faults.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{
///     Command,
///     Error,
///     SendState,
///     Session,
///     Submission,
/// };
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// let token = request.map(|permit| permit.token());
/// assert_eq!(
///     token.and_then(|key| session.mark_attempt(key, 2)),
///     Ok(()),
///     "record submission attempt"
/// );
/// assert_eq!(
///     token.and_then(|key| session.sent(key, 3)),
///     Ok(()),
///     "local completion"
/// );
/// assert_eq!(
///     session.submission(),
///     Some(Submission {
///         command: Command::Voltage,
///         state: SendState::LocallyComplete,
///         attempted_at_ms: Some(2),
///         completed_at_ms: Some(3)
///     }),
///     "both local times retained"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submission {
    /// Exact compiled command for this attempt.
    pub command: Command,
    /// Local submission observation, never a physical delivery assertion.
    pub state: SendState,
    /// Boot-relative milliseconds immediately before submission, if attempted.
    pub attempted_at_ms: Option<u64>,
    /// Boot-relative local completion milliseconds, if observed.
    pub completed_at_ms: Option<u64>,
}

/// Nonforgeable local completion identity; copying it does not duplicate a permit.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, Session, Token};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// let token: Result<Token, Error> = request.map(|permit| permit.token());
/// assert_eq!(
///     token.and_then(|key| session.validate(key, 1)),
///     Ok(()),
///     "current send permit"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// Explicit connection/operation identity.
    epoch: Epoch,
    /// Nonwrapping serial within this single-use owner.
    serial: u16,
}

/// A duplicate command permit could issue the same confirmed ECU request twice.
impl !Copy for Request {}

/// Affine exact request; no public constructor or arbitrary payload input exists.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, Request, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// assert!(matches!(request.as_ref(),Ok(permit) if Request::bytes(permit)==[0x1f,0x12,0,0]),"fixed voltage query");
/// assert!(
///     matches!(session.next_request(epoch, 1, true), Ok(None)),
///     "no second permit"
/// );
/// ```
#[derive(Debug)]
pub struct Request {
    /// Completion identity retained by the caller before moving this owner into I/O.
    token: Token,
    /// Complete header/body, bounded by the largest fixed arbitration frame.
    bytes: [u8; 19],
    /// Initialized request prefix in bytes.
    len: u8,
}
impl Request {
    /// Returns the exact immutable application frame; extracting it performs no I/O.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Request, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// assert!(matches!(request.as_ref(),Ok(permit) if Request::bytes(permit)==[0x1f,0x12,0,0]),"fixed voltage query");
    /// ```
    #[must_use = "submit only the exact authorized bytes"]
    #[inline]
    pub fn bytes(&self) -> &[u8] { self.bytes.get(..usize::from(self.len)).unwrap_or_default() }

    /// Returns the identity checked immediately before writing and on local completion.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Request, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| Request::token(&permit));
    /// assert_eq!(
    ///     token.and_then(|key| session.validate(key, 1)),
    ///     Ok(()),
    ///     "current send permit"
    /// );
    /// ```
    #[must_use = "bind completion to this permit"]
    #[inline]
    pub const fn token(&self) -> Token { self.token }
}

/// Raw read result; positive data remain unqualified even when widths match.
///
/// # Examples
///
/// Replay setup and a nondefault diagnostic session entirely in memory.
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Command, Error, Event, ReadStatus, Session};
/// use dashboard_core::ble::canyonero::reads::ReadId;
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 1,
///     maintenance: 0,
/// };
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "capacity reserved");
/// let send = |owner: &mut Session| {
///     let token = owner
///         .next_request(epoch, 1, true)
///         .and_then(|permit| permit.ok_or(Error::State))
///         .map(|request| request.token());
///     assert_eq!(
///         token.and_then(|key| owner.mark_attempt(key, 1)),
///         Ok(()),
///         "attempt"
///     );
///     assert_eq!(
///         token.and_then(|key| owner.sent(key, 1)),
///         Ok(()),
///         "local completion"
///     );
/// };
/// send(&mut session);
/// assert_eq!(
///     session.receive(epoch, 1, &[0x1F, 0x92, 0, 2, 0x35, 0xE8]),
///     Ok(Event::Voltage(13_800)),
///     "voltage"
/// );
/// send(&mut session);
/// assert_eq!(
///     session.receive(epoch, 1, &[0x1F, 0xB0, 0, 1, 7]),
///     Ok(Event::Opened(7)),
///     "fresh handle"
/// );
/// send(&mut session);
/// assert_eq!(
///     session.receive(epoch, 1, &[0x1F, 0x80, 0, 0]),
///     Ok(Event::Configured),
///     "arbitration"
/// );
/// send(&mut session);
/// let response = [
///     0x1F, 0xB2, 0, 11, 7, 0, 0, 7, 0xE8, 0, 4, 0x62, 0xF1, 0x86, 2,
/// ];
/// assert_eq!(
///     session.receive(epoch, 1, &response),
///     Ok(Event::ReadComplete {
///         id: ReadId::ActiveSession,
///         status: ReadStatus::SessionNotDefault
///     }),
///     "nondefault session"
/// );
/// send(&mut session);
/// assert_eq!(
///     session.submission().map(|record| record.command),
///     Some(Command::Close),
///     "only close may follow"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    /// Complete correlated positive payload, available through [`Session::read_data`].
    Positive,
    /// Complete exact negative reply with original NRC.
    Negative(
        /// Exact non-pending NRC; no automatic repair or retry follows.
        u8,
    ),
    /// F186 did not contain exactly01; subsequent reads are prohibited.
    SessionNotDefault,
}

/// Small synchronous observation; the caller copies evidence before requesting more work.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, Event, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// let request = session
///     .next_request(epoch, 1, true)
///     .and_then(|permit| permit.ok_or(Error::State));
/// let token = request.map(|permit| permit.token());
/// assert_eq!(
///     token.and_then(|key| session.mark_attempt(key, 2)),
///     Ok(()),
///     "record submission attempt"
/// );
/// assert_eq!(
///     token.and_then(|key| session.sent(key, 3)),
///     Ok(()),
///     "local completion"
/// );
/// assert_eq!(
///     session.receive(epoch, 4, &[0x1F, 0x92]),
///     Ok(Event::Pending),
///     "incomplete voltage response"
/// );
/// assert_eq!(
///     session.receive(epoch, 5, &[0, 2, 0x35, 0xE8]),
///     Ok(Event::Voltage(13_800)),
///     "assembled millivolts"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// More envelope/ISO-TP bytes are required; no new request is authorized.
    Pending,
    /// Adapter supply in raw millivolts; zero is a valid reported wire value.
    Voltage(
        /// Adapter-reported supply in millivolts, including zero.
        u16,
    ),
    /// Fresh automotive handle, not a reusable saved capability.
    Opened(
        /// Fresh B0 handle; zero has no special meaning in this raw-channel contract.
        u8,
    ),
    /// Fixed arbitration was acknowledged by the pending generic OK only.
    Configured,
    /// A correlated bounded first frame or block boundary permits one fixed CTS.
    FlowControlNeeded,
    /// One read result is retained until the next permit is issued.
    ReadComplete {
        /// Compiled read whose exact response echo was admitted.
        id: ReadId,
        /// Raw outcome; no variant qualifies a dashboard measurement.
        status: ReadStatus,
    },
    /// Matching CLOSE reply arrived; caller still must disconnect and confirm link cleanup.
    Finished,
}

/// What the borrowed evidence prefix represents; no transport traffic is replayable from it.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, EvidenceKind, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// assert_eq!(
///     session.reject_queued(epoch, 1, b"early"),
///     Err(Error::Frame),
///     "reject queued input"
/// );
/// assert_eq!(
///     session.evidence(),
///     (EvidenceKind::Envelope, b"early".as_slice()),
///     "retain the rejected bytes"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceKind {
    /// Last complete or current partial `CANyonero` envelope, including its header.
    Envelope,
    /// Complete reassembled UDS service/identifier/data bytes.
    DiagnosticPayload,
}

/// Private sequencing state; ready is distinct from having issued an affine permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// No explicit authorization has arrived.
    Idle,
    /// Exactly this compiled operation may issue a permit after evidence reservation.
    Ready(
        /// Sole next compiled command, contingent on an evidence reservation.
        Command,
    ),
    /// One permit is outstanding; no receive or second permit is admitted.
    Sending(
        /// Command bound to the outstanding affine permit.
        Command,
    ),
    /// Local submission completed and this reply alone is expected.
    Awaiting(
        /// Locally submitted command whose exact response is expected.
        Command,
    ),
    /// Matching close observed; physical cleanup remains the owner's responsibility.
    Finished,
    /// First terminal failure retained; no further application bytes allowed.
    Failed,
}

/// Pure bounded collection owner. Construct once per explicit confirmed operation.
///
/// The owner preserves unique epochs even across new instances. Requires a fresh channel
/// and external link cleanup; cannot prove adapter semantics or authenticate a peer.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::Epoch;
/// use dashboard_core::ble::canyonero::collection::{Error, Session};
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// let mut session = Session::new();
/// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
/// assert_eq!(
///     session.cancel(epoch, 1),
///     Err(Error::Cancelled),
///     "operator stopped collection"
/// );
/// assert!(!session.ready_for_request(), "no permit available");
/// ```
pub struct Session {
    /// Current explicit generation, absent before start.
    epoch: Option<Epoch>,
    /// Ordered command and reply state.
    phase: Phase,
    /// First terminal failure, never replaced by cleanup observations.
    fault: Option<Error>,
    /// Last accepted monotonic milliseconds.
    last_ms: u64,
    /// Immutable whole-run deadline in milliseconds.
    run_deadline: u64,
    /// Exclusive command/reply deadline in boot milliseconds, capped by the run and unchanged by CTS.
    step_deadline: u64,
    /// Exclusive boot millisecond limit while sending, never later than the reply deadline.
    send_deadline: u64,
    /// Sole automotive handle from this run's exact B0 response.
    handle: Option<u8>,
    /// Last nonwrapping permit serial.
    serial: u16,
    /// Latest permit's retained local submission evidence.
    submission: Option<Submission>,
    /// Shared reviewed ISO-TP receiver; no second transport engine is implemented.
    rx: IsoTpRx,
    /// True after admitting a correlated FF, until response completion/reset.
    segmented: bool,
    /// Number of accepted NRC78 replies for the current fixed request.
    pending: u8,
    /// Declared UDS response length including service/echo, zero until first-frame admission.
    response_bytes: u8,
    /// One shared envelope/reassembled-evidence allocation.
    wire: [u8; WIRE_MAX],
    /// Current incomplete envelope prefix length, zero between envelopes.
    frame_len: usize,
    /// Retained raw evidence length; next receive/permit may replace it.
    evidence_len: usize,
    /// Meaning of the retained prefix.
    evidence_kind: EvidenceKind,
    /// Last completed read identity/status, while its data remain borrowed.
    result: Option<(ReadId, ReadStatus)>,
}
impl Default for Session {
    /// Returns an idle owner with no admitted request or hardware resource.
    ///
    /// After a fresh start the default owner rejects an early envelope.
    /// See [`queued_data_omitted_from_debug`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Session {
    /// Returns an idle owner without performing I/O or allocating a hardware resource.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::collection::Session;
    /// let session = Session::new();
    /// assert!(!session.ready_for_request(), "no permit available");
    /// assert_eq!(session.deadline_ms(), None, "no deadline while idle");
    /// ```
    #[must_use = "keep one state machine per confirmed operation"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            epoch: None,
            phase: Phase::Idle,
            fault: None,
            last_ms: 0,
            run_deadline: 0,
            step_deadline: 0,
            send_deadline: 0,
            handle: None,
            serial: 0,
            submission: None,
            rx: IsoTpRx::new(),
            segmented: false,
            pending: 0,
            response_bytes: 0,
            wire: [0; WIRE_MAX],
            frame_len: 0,
            evidence_len: 0,
            evidence_kind: EvidenceKind::Envelope,
            result: None,
        }
    }

    /// Admits explicit nonzero `epoch` at monotonic `now_ms` with `can_store` reservation.
    /// One instance starts once. Failure is terminal; no request is returned or transmitted.
    ///
    /// # Errors
    ///
    /// Invalid state, zero connection or operation, missing reservation or clock overflow blocks all sends.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(
    ///     session.start(epoch, 0, false),
    ///     Err(Error::Capacity),
    ///     "missing reservation"
    /// );
    /// assert!(!session.ready_for_request(), "no permit available");
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        can_store: bool,
    ) -> Result<(), Error> {
        if self.phase != Phase::Idle || epoch.connection == 0 || epoch.operation == 0 {
            return self.fail(Error::State);
        }
        if !can_store {
            return self.fail(Error::Capacity);
        }
        let Some(deadline) = now_ms.checked_add(RUN_MS) else {
            return self.fail(Error::Clock);
        };
        self.epoch = Some(epoch);
        self.last_ms = now_ms;
        self.run_deadline = deadline;
        self.step_deadline = deadline;
        self.phase = Phase::Ready(Command::Voltage);
        Ok(())
    }

    /// Returns whether a next-command permit is pending. The owner must reject any already
    /// queued SDU before issuing it; this observation does not validate clock or generation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::Session;
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert!(!session.ready_for_request(), "no permit available");
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert!(session.ready_for_request(), "permit available");
    /// ```
    #[must_use = "check queued input before issuing a permit"]
    #[inline]
    pub const fn ready_for_request(&self) -> bool { matches!(self.phase, Phase::Ready(_)) }

    /// Rejects unsolicited `bytes` before local submission for current `epoch` at `now_ms`.
    /// Retains at most 245 incoming bytes as an envelope prefix, then revokes even a
    /// prepared but unattempted permit. Wrong epochs preserve state. After an attempt,
    /// misuse faults State. Empty or oversized SDUs also fault Frame.
    /// Returns Frame after retaining the prefix, or the earlier epoch/time/state rejection;
    /// this rejection path never returns success.
    ///
    /// # Errors
    ///
    /// Always fails. Stale epochs leave evidence intact. Current unexpected traffic revokes all permits.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(
    ///     session.reject_queued(epoch, 1, b"early"),
    ///     Err(Error::Frame),
    ///     "reject queued input"
    /// );
    /// assert!(session.finished(), "no further commands");
    /// ```
    #[inline]
    pub fn reject_queued(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        bytes: &[u8],
    ) -> Result<(), Error> {
        self.check(epoch, now_ms)?;
        let preparing = matches!(self.phase, Phase::Sending(_))
            && self
                .submission
                .is_some_and(|last| last.state == SendState::NotAttempted);
        if !self.ready_for_request() && !preparing {
            return self.fail(Error::State);
        }
        let Some(count) = append_prefix(&mut self.wire, 0, bytes) else {
            return self.fail(Error::Frame);
        };
        self.frame_len = 0;
        self.evidence_len = count;
        self.evidence_kind = EvidenceKind::Envelope;
        self.result = None;
        self.fail(Error::Frame)
    }

    /// Issues at most one exact permit for `epoch` at `now_ms`, only if `can_store`
    /// reserves evidence for this command and its bounded reply. None means waiting/finished.
    /// OPEN has two seconds for local submission and five seconds total from issue.
    /// Other commands share two seconds for submission and response. CTS inherits
    /// the outstanding read deadline and ISO-TP limit. The run cap always applies.
    /// Issuing a non-CTS permit invalidates borrowed previous-result bytes. CTS retains the
    /// latest received envelope for interrupted-reassembly evidence, not a full transcript. Failure stops all
    /// subsequent commands, including CLOSE; the owner must disconnect the transport.
    /// Returns Some owned permit when ready, None while awaiting or finished, or an admission error.
    ///
    /// # Errors
    ///
    /// Stale epochs, a prior fault, exhausted capacity, invalid timing or an exhausted serial prevent issuance.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert!(
    ///     matches!(session.next_request(epoch, 1, false), Err(Error::Capacity)),
    ///     "reservation lost"
    /// );
    /// assert!(session.finished(), "no further commands");
    /// ```
    #[inline]
    pub fn next_request(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        can_store: bool,
    ) -> Result<Option<Request>, Error> {
        self.check(epoch, now_ms)?;
        let Phase::Ready(command) = self.phase else {
            return Ok(None);
        };
        if !can_store {
            return self.fail(Error::Capacity);
        }
        let Some(serial) = self.serial.checked_add(1) else {
            return self.fail(Error::State);
        };
        if !matches!(command, Command::FlowControl(_)) {
            let budget = if command == Command::Open { OPEN_MS } else { STEP_MS };
            let Some(deadline) = now_ms.checked_add(budget) else {
                return self.fail(Error::Clock);
            };
            self.step_deadline = deadline.min(self.run_deadline);
            // Every budget covers the submission allowance. CTS keeps the
            // read's limits, further bounded by the current ISO-TP frame.
            self.send_deadline = now_ms.strict_add(STEP_MS).min(self.step_deadline);
        }
        self.serial = serial;
        self.phase = Phase::Sending(command);
        self.submission = Some(Submission {
            command,
            state: SendState::NotAttempted,
            attempted_at_ms: None,
            completed_at_ms: None,
        });
        self.frame_len = 0;
        if !matches!(command, Command::FlowControl(_)) {
            self.evidence_len = 0;
            self.evidence_kind = EvidenceKind::Envelope;
        }
        self.result = None;
        Ok(Some(self.encode(Token { epoch, serial }, command)?))
    }

    /// Validates `token` against this live sending phase and `now_ms` immediately before I/O.
    /// Stale tokens leave live state unchanged; faults/deadlines revoke even previously issued permits.
    /// Returns unit only for a current sending permit, otherwise the stale, state or timing error.
    ///
    /// # Errors
    ///
    /// Rejects stale tokens without mutation. A wrong phase, prior fault or expired budget blocks sending.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.validate(key, 1)),
    ///     Ok(()),
    ///     "current send permit"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.validate(key, 2001)),
    ///     Err(Error::Timeout),
    ///     "permit expired"
    /// );
    /// ```
    #[inline]
    pub fn validate(
        &mut self,
        token: Token,
        now_ms: u64,
    ) -> Result<(), Error> {
        if self.epoch != Some(token.epoch) || token.serial != self.serial {
            return Err(Error::Stale);
        }
        self.check(token.epoch, now_ms)?;
        if !matches!(self.phase, Phase::Sending(_)) {
            return self.fail(Error::State);
        }
        Ok(())
    }

    /// Records submission start for validated `token` at `now_ms`, before polling the writer.
    /// A second start is terminal. Timeout/cancellation retains `InFlightUnknown`, never unsent.
    /// Returns unit after recording the attempt, or a validation/state error without starting I/O.
    ///
    /// # Errors
    ///
    /// Rejects stale or expired authority, a missing submission and a second attempt.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 2)),
    ///     Ok(()),
    ///     "record submission attempt"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 3)),
    ///     Err(Error::State),
    ///     "no duplicate send attempt"
    /// );
    /// ```
    #[inline]
    pub fn mark_attempt(
        &mut self,
        token: Token,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.validate(token, now_ms)?;
        let Some(mut observation) = self.submission else {
            return self.fail(Error::State);
        };
        if observation.state != SendState::NotAttempted {
            return self.fail(Error::State);
        }
        observation.state = SendState::InFlightUnknown;
        observation.attempted_at_ms = Some(now_ms);
        self.submission = Some(observation);
        Ok(())
    }

    /// Records whole-SDU local completion for `token` at `now_ms`. This is not a CAN ACK.
    /// The observation survives a simultaneous deadline fault; late completion cannot authorize
    /// another command. The caller never retries a partial/unknown submission.
    /// Returns unit after entering the reply phase, or a token/state/timing/ISO-TP error;
    /// an admitted completion timestamp remains recorded even when the timing check fails.
    ///
    /// # Errors
    ///
    /// Rejects stale tokens, incorrect phase, timing faults and invalid ISO-TP state. Recorded local completion is
    /// retained.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 2)),
    ///     Ok(()),
    ///     "record submission attempt"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.sent(key, 3)),
    ///     Ok(()),
    ///     "local completion"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.sent(key, 4)),
    ///     Err(Error::State),
    ///     "no duplicate completion"
    /// );
    /// ```
    #[inline]
    pub fn sent(
        &mut self,
        token: Token,
        now_ms: u64,
    ) -> Result<(), Error> {
        if self.epoch != Some(token.epoch) || token.serial != self.serial {
            return Err(Error::Stale);
        }
        let Phase::Sending(command) = self.phase else {
            return self.fail(Error::State);
        };
        let Some(mut observation) = self.submission else {
            return self.fail(Error::State);
        };
        if observation.state != SendState::InFlightUnknown {
            return self.fail(Error::State);
        }
        observation.state = SendState::LocallyComplete;
        observation.completed_at_ms = Some(now_ms);
        self.submission = Some(observation);
        self.check(token.epoch, now_ms)?;
        match command {
            Command::Read(_) => {
                self.pending = 0;
                self.response_bytes = 0;
                self.segmented = false;
                self.rx.abort();
                if self
                    .rx
                    .begin(0x7E8, token.epoch.operation, now_ms, self.step_deadline)
                    .is_err()
                {
                    return self.fail(Error::Diagnostic);
                }
                self.phase = Phase::Awaiting(command);
            }
            Command::FlowControl(id) => {
                if self.rx.flow_control_sent(now_ms).is_err() {
                    return self.fail(Error::Diagnostic);
                }
                self.phase = Phase::Awaiting(Command::Read(id));
            }
            Command::Voltage | Command::Open | Command::Arbitration | Command::Close => {
                self.phase = Phase::Awaiting(command);
            }
        }
        Ok(())
    }

    /// Feeds one nonempty receive fragment `bytes` for `epoch` at `now_ms`. One envelope may span
    /// calls; any suffix/coalesced envelope fails before further authority is exposed.
    /// Exact type/handle/address/length/echo checks precede ISO-TP FC. Raw evidence remains
    /// borrowed until the next receive or permit. Current-operation errors are terminal and never grant CLOSE.
    /// Returns a pending, correlated reply or completion event, or an admission/protocol error.
    ///
    /// # Errors
    ///
    /// Rejects stale epochs, expired budgets, unexpected traffic, remote errors and uncorrelated or excessive
    /// diagnostics.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Event, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 2)),
    ///     Ok(()),
    ///     "record submission attempt"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.sent(key, 3)),
    ///     Ok(()),
    ///     "local completion"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 4, &[0x1F]),
    ///     Ok(Event::Pending),
    ///     "incomplete header"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 5, &[]),
    ///     Err(Error::Frame),
    ///     "empty input"
    /// );
    /// ```
    #[inline]
    pub fn receive(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        bytes: &[u8],
    ) -> Result<Event, Error> {
        self.check(epoch, now_ms)?;
        let Phase::Awaiting(command) = self.phase else {
            return self.fail(Error::State);
        };
        if bytes.is_empty() {
            return self.fail(Error::Frame);
        }
        if self.frame_len == 0 {
            self.evidence_len = 0;
            self.evidence_kind = EvidenceKind::Envelope;
        }
        let start = self.frame_len;
        let Some(end) = append_prefix(&mut self.wire, start, bytes) else {
            return self.fail(Error::Frame);
        };
        self.frame_len = end;
        self.evidence_len = end;
        if end.strict_sub(start) != bytes.len() || self.wire[0] != 0x1F {
            return self.fail(Error::Frame);
        }
        if self.frame_len < 4 {
            return Ok(Event::Pending);
        }
        let total = 4_usize.strict_add(usize::from(u16::from_be_bytes([self.wire[2], self.wire[3]])));
        if total > WIRE_MAX || self.frame_len > total {
            return self.fail(Error::Frame);
        }
        if self.frame_len < total {
            return Ok(Event::Pending);
        }
        self.frame_len = 0;
        let kind = self.wire[1];
        if matches!(kind, 0xE0..=0xE5 | 0xEF) {
            return self.fail(Error::Remote(kind));
        }
        match command {
            Command::Voltage if kind == 0x92 && total == 6 => {
                let voltage = u16::from_be_bytes([self.wire[4], self.wire[5]]);
                self.phase = Phase::Ready(Command::Open);
                Ok(Event::Voltage(voltage))
            }
            Command::Open if kind == 0xB0 && total == 5 => {
                let handle = self.wire[4];
                self.handle = Some(handle);
                self.phase = Phase::Ready(Command::Arbitration);
                Ok(Event::Opened(handle))
            }
            Command::Arbitration if kind == 0x80 && total == 4 => {
                self.phase = Phase::Ready(Command::Read(ReadId::ALL[0]));
                Ok(Event::Configured)
            }
            Command::Read(id) if kind == 0xB2 => self.receive_can(id, now_ms, total),
            Command::Close
                if self
                    .wire
                    .get(..total)
                    .is_some_and(|reply| matches_close(reply, self.handle)) =>
            {
                self.phase = Phase::Finished;
                Ok(Event::Finished)
            }
            Command::Voltage
            | Command::Open
            | Command::Arbitration
            | Command::Read(_)
            | Command::FlowControl(_)
            | Command::Close => self.fail(Error::Frame),
        }
    }

    /// Checks `epoch` and immutable deadlines at `now_ms` without issuing any command.
    /// Returns unit if current and within its active budgets, or the first timing/fault rejection;
    /// a clean finished session remains accepted without refreshing deadlines.
    ///
    /// # Errors
    ///
    /// Rejects stale epochs and active clock or transport deadline violations, preserving the first fault.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(session.tick(epoch, 79_999), Ok(()), "before run limit");
    /// assert_eq!(
    ///     session.tick(epoch, 80_000),
    ///     Err(Error::Timeout),
    ///     "inclusive run deadline"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.check(epoch, now_ms)
    }

    /// Stops this `epoch` at `now_ms`; retained first fault/submission/raw bytes survive.
    /// No automotive CLOSE is authorized; caller disconnects CoC/link and confirms cleanup.
    /// Returns Cancelled after stopping, or an earlier epoch/timing/fault error; never returns success.
    ///
    /// # Errors
    ///
    /// Always rejects further work. An earlier fault takes precedence and a stale epoch changes nothing.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(
    ///     session.cancel(epoch, 1),
    ///     Err(Error::Cancelled),
    ///     "operator stopped collection"
    /// );
    /// assert!(session.finished(), "no further commands");
    /// ```
    #[inline]
    pub fn cancel(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.check(epoch, now_ms)?;
        self.fail(Error::Cancelled)
    }

    /// Returns the first terminal failure, if any; not a vehicle diagnosis.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(session.fault(), None, "no failure yet");
    /// assert_eq!(
    ///     session.reject_queued(epoch, 1, b"early"),
    ///     Err(Error::Frame),
    ///     "reject queued input"
    /// );
    /// assert_eq!(
    ///     session.fault(),
    ///     Some(Error::Frame),
    ///     "framing failure latched"
    /// );
    /// ```
    #[must_use = "report the first terminal failure"]
    #[inline]
    pub const fn fault(&self) -> Option<Error> { self.fault }

    /// Returns true after a matching CLOSE or a terminal fault; physical cleanup is separate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert!(!session.finished(), "active run");
    /// assert_eq!(
    ///     session.reject_queued(epoch, 1, b"early"),
    ///     Err(Error::Frame),
    ///     "reject queued input"
    /// );
    /// assert!(session.finished(), "no further commands");
    /// ```
    #[must_use = "stop requesting work at termination"]
    #[inline]
    pub const fn finished(&self) -> bool { matches!(self.phase, Phase::Finished | Phase::Failed) }

    /// Returns latest issued-command submission evidence, including uncertain partial effects.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Command, Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(session.submission(), None, "no permit issued");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// assert_eq!(
    ///     request.map(|permit| permit.bytes().len()),
    ///     Ok(4),
    ///     "one header without body"
    /// );
    /// assert_eq!(
    ///     session.submission().map(|item| item.command),
    ///     Some(Command::Voltage),
    ///     "voltage query first"
    /// );
    /// ```
    #[must_use = "retain any uncertain partial send"]
    #[inline]
    pub const fn submission(&self) -> Option<Submission> { self.submission }

    /// Returns accepted NRC78 count for this read, at most four after `PendingLimit` failure.
    ///
    /// # Examples
    ///
    /// An incomplete envelope is distinct from a diagnostic response-pending code.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Event, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 2)),
    ///     Ok(()),
    ///     "record submission attempt"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.sent(key, 3)),
    ///     Ok(()),
    ///     "local completion"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 4, &[0x1F]),
    ///     Ok(Event::Pending),
    ///     "incomplete header"
    /// );
    /// assert_eq!(session.pending_count(), 0, "no diagnostic pending code");
    /// ```
    #[must_use = "record bounded pending replies"]
    #[inline]
    pub const fn pending_count(&self) -> u8 { self.pending }

    /// Returns the admitted SF/FF UDS length including service/echo, at most 67 bytes.
    /// None means no correlated first frame was admitted for the current read.
    ///
    /// # Examples
    ///
    /// A voltage envelope has no diagnostic response length.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Event, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// let token = request.map(|permit| permit.token());
    /// assert_eq!(
    ///     token.and_then(|key| session.mark_attempt(key, 2)),
    ///     Ok(()),
    ///     "record submission attempt"
    /// );
    /// assert_eq!(
    ///     token.and_then(|key| session.sent(key, 3)),
    ///     Ok(()),
    ///     "local completion"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 4, &[0x1F, 0x92, 0, 2, 0x35, 0xE8]),
    ///     Ok(Event::Voltage(13_800)),
    ///     "big-endian millivolts"
    /// );
    /// assert_eq!(session.response_bytes(), None, "no diagnostic payload");
    /// ```
    #[must_use = "retain the declared diagnostic length"]
    #[inline]
    pub const fn response_bytes(&self) -> Option<u8> {
        if self.response_bytes == 0 {
            None
        } else {
            Some(self.response_bytes)
        }
    }

    /// Returns retained raw bytes and their representation, without copying or replay authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, EvidenceKind, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(
    ///     session.reject_queued(epoch, 1, b"early"),
    ///     Err(Error::Frame),
    ///     "reject queued input"
    /// );
    /// assert_eq!(
    ///     session.evidence(),
    ///     (EvidenceKind::Envelope, b"early".as_slice()),
    ///     "retain the rejected bytes"
    /// );
    /// ```
    #[must_use = "preserve the latest raw bytes and their provenance"]
    #[inline]
    pub fn evidence(&self) -> (EvidenceKind, &[u8]) {
        (
            self.evidence_kind,
            self.wire.get(..self.evidence_len).unwrap_or_default(),
        )
    }

    /// Returns the last positive data bytes after service/DID echo, or an empty slice for
    /// negatives/no result. `SessionNotDefault` retains its received positive bytes as evidence.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(
    ///     session.reject_queued(epoch, 1, b"early"),
    ///     Err(Error::Frame),
    ///     "reject queued input"
    /// );
    /// assert!(
    ///     session.read_data().is_empty(),
    ///     "failed frames are not read data"
    /// );
    /// assert_eq!(session.evidence().1, b"early", "retain failed evidence");
    /// ```
    #[must_use = "inspect returned data before the next request"]
    #[inline]
    pub fn read_data(&self) -> &[u8] {
        match self.result {
            Some((_, ReadStatus::Positive | ReadStatus::SessionNotDefault)) if self.evidence_len >= 3 => {
                self.wire.get(3..self.evidence_len).unwrap_or_default()
            }
            _ => &[],
        }
    }

    /// Returns the earliest exclusive expiry in boot-relative milliseconds while
    /// active, otherwise None. Arm this wake even when I/O stalls. The submission,
    /// reply and run limits apply alongside ISO-TP's inclusive frame limit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::Epoch;
    /// use dashboard_core::ble::canyonero::collection::{Error, Session};
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// let mut session = Session::new();
    /// assert_eq!(session.deadline_ms(), None, "no deadline while idle");
    /// assert_eq!(session.start(epoch, 0, true), Ok(()), "space reserved");
    /// assert_eq!(session.deadline_ms(), Some(80_000), "whole run deadline");
    /// let request = session
    ///     .next_request(epoch, 1, true)
    ///     .and_then(|permit| permit.ok_or(Error::State));
    /// assert_eq!(
    ///     request.map(|permit| permit.bytes().len()),
    ///     Ok(4),
    ///     "one header without body"
    /// );
    /// assert_eq!(session.deadline_ms(), Some(2001), "two seconds from issue");
    /// ```
    #[must_use = "apply the active deadline without extending it"]
    #[inline]
    pub const fn deadline_ms(&self) -> Option<u64> {
        let deadline = match self.phase {
            Phase::Idle | Phase::Finished | Phase::Failed => return None,
            Phase::Sending(_) => self.send_deadline,
            Phase::Ready(_) | Phase::Awaiting(_) => self.step_deadline,
        };
        match self.rx.expires_at_ms() {
            Some(expiry) if expiry < deadline => Some(expiry),
            _ => Some(deadline),
        }
    }

    /// Constructs only literal setup/cleanup or the compiled read/CTS frame for private `command`.
    /// `token` binds completion. Missing fresh handle faults before returning a permit.
    ///
    /// # Errors
    ///
    /// Fails without a permit when the command requires a fresh adapter handle that is absent.
    ///
    /// The first permit is exactly 1F 12 00 00 and cannot be taken twice.
    /// See [`explicit_start_only_grants_fixed_voltage_query`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    fn encode(
        &mut self,
        token: Token,
        command: Command,
    ) -> Result<Request, Error> {
        let mut bytes = [0; 19];
        bytes[0] = 0x1F;
        let len = match command {
            Command::Voltage => {
                bytes[1] = 0x12;
                4
            }
            Command::Open => {
                bytes[..10].copy_from_slice(&[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0]);
                10
            }
            Command::Arbitration | Command::Read(_) | Command::FlowControl(_) | Command::Close => {
                let Some(handle) = self.handle else {
                    return self.fail(Error::State);
                };
                bytes[4] = handle;
                match command {
                    Command::Arbitration => {
                        bytes[1] = 0x34;
                        bytes[3] = 15;
                        bytes[5..].copy_from_slice(&[0, 0, 7, 0xE0, 0, 0, 0, 7, 0xE8, 0, 0, 7, 0xFF, 0]);
                        19
                    }
                    Command::Read(id) => {
                        bytes[1] = 0x33;
                        bytes[3] = 9;
                        bytes[5] = 3;
                        bytes[6..9].copy_from_slice(&id.request());
                        13
                    }
                    Command::FlowControl(_) => {
                        bytes[1] = 0x33;
                        bytes[3] = 9;
                        bytes[5..13].copy_from_slice(&[0x30, 4, 5, 0, 0, 0, 0, 0]);
                        13
                    }
                    Command::Close => {
                        bytes[1] = 0x31;
                        bytes[3] = 1;
                        5
                    }
                    Command::Open | Command::Voltage => return self.fail(Error::State),
                }
            }
        };
        Ok(Request { token, bytes, len })
    }

    /// Admits fixed B2 identity and correlated SF/FF before shared ISO-TP can request FC.
    /// `id` is the outstanding compiled read; `now_ms` is the checked monotonic receive time.
    /// `total` is a completely admitted envelope length; never indexes outside its prefix.
    /// Returns receive progress, correlated FC authority or the completed read, otherwise an error.
    /// Completed replies replace envelope evidence with the full bounded diagnostic payload.
    ///
    /// # Errors
    ///
    /// Rejects foreign traffic, bad segmentation, a fourth pending response and malformed or uncorrelated payloads.
    ///
    /// Only the exact default-session echo 62 F1 86 01 grants the F19E follow-up.
    /// See [`default_session_reply_gates_next_literal_read`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    fn receive_can(
        &mut self,
        id: ReadId,
        now_ms: u64,
        total: usize,
    ) -> Result<Event, Error> {
        if !(11..=18).contains(&total)
            || Some(self.wire[4]) != self.handle
            || self.wire[5..9] != [0, 0, 7, 0xE8]
            || self.wire[9] != 0
        {
            return self.fail(Error::Diagnostic);
        }
        let Some(data) = self.wire.get(10..total) else {
            return self.fail(Error::Diagnostic);
        };
        if !self.segmented {
            // Validate the response echo before ISO-TP can authorize a CTS.
            let Some((&pci, rest)) = data.split_first() else {
                return self.fail(Error::Diagnostic);
            };
            let size = pci & 15;
            match pci >> 4_u32 {
                0 => {
                    let Some(payload) = rest.get(..usize::from(size)) else {
                        return self.fail(Error::Diagnostic);
                    };
                    if !(3..=7).contains(&size) || id.classify(payload).is_err() {
                        return self.fail(Error::Diagnostic);
                    }
                    self.response_bytes = size;
                }
                1 => {
                    let &[low, 0x62, hi, lo, _, _, _] = rest else {
                        return self.fail(Error::Diagnostic);
                    };
                    // The entire admitted length range fits in the low byte.
                    if size != 0
                        || !(8..=67).contains(&low)
                        || u16::from_be_bytes([hi, lo]) != id.did()
                        || id == ReadId::ActiveSession
                    {
                        return self.fail(Error::Diagnostic);
                    }
                    self.segmented = true;
                    self.response_bytes = low;
                }
                _ => return self.fail(Error::Diagnostic),
            }
        }
        let Ok(frame) = CanFrame::new(0x7E8, data) else {
            return self.fail(Error::Diagnostic);
        };
        let Some(epoch) = self.epoch else {
            return self.fail(Error::State);
        };
        let rx_epoch = epoch.operation;
        let event = self.rx.on_frame_ref(&frame, rx_epoch, now_ms);
        match event {
            Ok(RxEventRef::Pending) => Ok(Event::Pending),
            Ok(RxEventRef::FlowControl([0x30, 4, 5, 0, 0, 0, 0, 0])) => {
                self.phase = Phase::Ready(Command::FlowControl(id));
                Ok(Event::FlowControlNeeded)
            }
            Ok(RxEventRef::Complete(payload)) => {
                self.segmented = false;
                let status = match id.classify(payload) {
                    Ok(Reply::Pending) => {
                        self.pending = self.pending.strict_add(1);
                        if self.pending > 3 {
                            return self.fail(Error::PendingLimit);
                        }
                        if self.rx.begin(0x7E8, rx_epoch, now_ms, self.step_deadline).is_err() {
                            return self.fail(Error::Diagnostic);
                        }
                        return Ok(Event::Pending);
                    }
                    Ok(Reply::Negative(&code)) => ReadStatus::Negative(code),
                    Ok(Reply::Positive { data: _, schema: _ })
                        if id == ReadId::ActiveSession && payload != [0x62, 0xF1, 0x86, 1] =>
                    {
                        ReadStatus::SessionNotDefault
                    }
                    Ok(Reply::Positive { data: _, schema: _ }) => ReadStatus::Positive,
                    Err(_) => return self.fail(Error::Diagnostic),
                };
                let Some(target) = self.wire.get_mut(..payload.len()) else {
                    return self.fail(Error::Diagnostic);
                };
                target.copy_from_slice(payload);
                self.evidence_len = payload.len();
                self.evidence_kind = EvidenceKind::DiagnosticPayload;
                self.result = Some((id, status));
                let next = if id == ReadId::ActiveSession && status != ReadStatus::Positive {
                    Command::Close
                } else {
                    ReadId::ALL
                        .get(id.index().strict_add(1))
                        .copied()
                        .map_or(Command::Close, Command::Read)
                };
                self.phase = Phase::Ready(next);
                Ok(Event::ReadComplete { id, status })
            }
            Ok(RxEventRef::Ignored | RxEventRef::Overflow(_) | RxEventRef::FlowControl(_)) | Err(_) => {
                self.fail(Error::Diagnostic)
            }
        }
    }

    /// Checks exact `epoch`, monotonic `now_ms`, immutable budgets and active ISO-TP timing.
    /// Stale identities never alter clock/fault state. Finished calls emit no new authority.
    /// Returns unit for a healthy active or clean finished session; otherwise returns the
    /// stale identity or retained first fault, latching newly observed clock/deadline failures.
    ///
    /// # Errors
    ///
    /// Reports a stale epoch or first fault. Clock reversal and deadline expiry terminate active work.
    ///
    /// An expired send cannot grant receive authority.
    /// See [`writer_completion_cannot_restore_expired_or_consumed_authority`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    #[inline(never)]
    fn check(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<(), Error> {
        if self.epoch != Some(epoch) {
            return Err(Error::Stale);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        if self.phase == Phase::Finished {
            return Ok(());
        }
        if now_ms < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now_ms;
        if self.deadline_ms().is_some_and(|deadline| now_ms >= deadline) {
            return self.fail(Error::Timeout);
        }
        if self.rx.poll_timeout(now_ms).is_err() {
            return self.fail(Error::Timeout);
        }
        Ok(())
    }

    /// Latches `error`, aborts receive authority and rejects every future command.
    /// Retains submission and bounded raw evidence; no adapter cleanup bytes are generated.
    /// Returns Err with the first latched failure and never constructs a successful T value.
    ///
    /// # Errors
    ///
    /// Always returns the first failure, including when a later error is supplied.
    ///
    /// Queued input before the permit permanently latches a frame error.
    /// See [`queued_receive_before_a_ready_permit_is_terminal_and_retained`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    fn fail<T>(
        &mut self,
        error: Error,
    ) -> Result<T, Error> {
        let first = *self.fault.get_or_insert(error);
        self.phase = Phase::Failed;
        self.rx.abort();
        Err(first)
    }
}

impl fmt::Debug for Session {
    /// Report session progress without exposing transport data or device identities.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A framing fault sets the summary flag without printing the retained bytes.
    /// See [`queued_data_omitted_from_debug`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/ble/canyonero/collection.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Session")
            .field("last_ms", &self.last_ms)
            .field("serial", &self.serial)
            .field("fault_is_some", &self.fault.is_some())
            .field("response_bytes", &self.response_bytes)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Production-sequencing regressions with literal synthetic wire traces and no device I/O.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Returns unit after verifying that stale input is retained but excluded from diagnostics.
    ///
    /// # Errors
    ///
    /// Reports an incorrect terminal fault, missing evidence or exposed bytes.
    #[test]
    fn queued_data_omitted_from_debug() -> Result<(), String> {
        let mut session = Session::default();
        session.start(EPOCH, 10, true).checked()?;
        check_eq!(session.reject_queued(EPOCH, 11, b"private"), Err(Error::Frame));
        check_eq!(session.evidence(), (EvidenceKind::Envelope, b"private".as_slice()));
        let summary = format!("{session:?}");
        check!(summary.contains("fault_is_some: true"));
        check!(!summary.contains("private"));
        check!(!summary.contains("112, 114, 105"));
        Ok(())
    }

    /// Fixed synthetic operation identity, never a real peer.
    const EPOCH: Epoch = Epoch {
        connection: 1,
        operation: 1,
        maintenance: 0,
    };
    /// A positive F186 read with value one admits subsequent identity reads.
    const DEFAULT_SESSION: Event = Event::ReadComplete {
        id: ReadId::ActiveSession,
        status: ReadStatus::Positive,
    };
    /// Returns unit if queued pre-CTS or pre-read traffic ends collection with its raw prefix intact.
    ///
    /// # Errors
    ///
    /// Fails if queued data grants another command or the retained prefix changes.
    #[test]
    fn queued_receive_before_a_ready_permit_is_terminal_and_retained() -> Result<(), String> {
        for flow_control in [false, true] {
            let mut session = if flow_control { identity_read()? } else { configured()? };
            check!(!session.ready_for_request());
            if flow_control {
                check_eq!(
                    receive_can(&mut session, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
                    Ok(Event::FlowControlNeeded),
                    "a matching first frame must request CTS"
                );
            } else {
                check_eq!(
                    receive_can(&mut session, &[4, 0x62, 0xF1, 0x86, 1]),
                    Ok(DEFAULT_SESSION),
                    "confirm the default session before issuing the next read"
                );
            }
            check!(session.ready_for_request());
            let bytes = [0x1F, 0xB2, 0, 11, 0x2A, 0, 0, 7, 0xE8, 0, 0x21, 4, 5, 6, 7];
            let wrong = Epoch { operation: 2, ..EPOCH };
            check_eq!(session.reject_queued(wrong, u64::MAX, &bytes), Err(Error::Stale));
            check!(session.ready_for_request());
            check_eq!(session.reject_queued(EPOCH, 10, &bytes), Err(Error::Frame));
            check!(!session.ready_for_request());
            check_eq!(session.evidence(), (EvidenceKind::Envelope, &bytes[..]));
            check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
            check_eq!(session.reject_queued(EPOCH, 10, &[0]), Err(Error::Frame));
            check_eq!(session.evidence().1, bytes);
        }
        let mut session = Session::new();
        session.start(EPOCH, 10, true).checked()?;
        let bytes = [0xA5; 246];
        check_eq!(session.reject_queued(EPOCH, 10, &bytes), Err(Error::Frame));
        check_eq!(session.evidence().1, &bytes[..245]);
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
        Ok(())
    }

    /// Returns unit when the timer wakes on the first invalid millisecond of a
    /// stalled CTS write or missing consecutive frame, capped by the original read.
    ///
    /// # Errors
    ///
    /// Reports lost frame deadlines, submission evidence or authority after expiry.
    #[test]
    fn stalled_iso_tp_work_wakes_before_the_read_deadline() -> Result<(), String> {
        for completion_ms in [None, Some(20), Some(1_010)] {
            let mut session = identity_read()?;
            check_eq!(session.deadline_ms(), Some(2_010));
            check_eq!(
                receive_can(&mut session, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
                Ok(Event::FlowControlNeeded)
            );
            check_eq!(session.deadline_ms(), Some(1_011));
            let cts = session.next_request(EPOCH, 11, true).checked()?.checked()?;
            session.mark_attempt(cts.token(), 12).checked()?;
            check_eq!(session.deadline_ms(), Some(1_011));
            let (expiry, state) = if let Some(sent_ms) = completion_ms {
                session.sent(cts.token(), sent_ms).checked()?;
                (if sent_ms == 20 { 1_021 } else { 2_010 }, SendState::LocallyComplete)
            } else {
                (1_011, SendState::InFlightUnknown)
            };
            check_eq!(session.deadline_ms(), Some(expiry));
            session.tick(EPOCH, expiry.strict_sub(1)).checked()?;
            check_eq!(session.tick(EPOCH, expiry), Err(Error::Timeout));
            check_eq!(session.submission().checked()?.state, state);
            check_eq!(session.next_request(EPOCH, expiry, true).err(), Some(Error::Timeout));
        }
        Ok(())
    }

    /// Returns unit if a CTS permit preserves the final received envelope through timeout.
    ///
    /// # Errors
    ///
    /// Reports a CTS timing, block boundary or retained evidence mismatch.
    #[test]
    fn cts_timeout_preserves_last_received_envelope_and_declared_length() -> Result<(), String> {
        for after_block in [false, true] {
            let mut session = identity_read()?;
            check_eq!(
                receive_can(&mut session, &[0x10, 67, 0x62, 0xF1, 0x9E, 1, 2, 3]),
                Ok(Event::FlowControlNeeded),
                "a matching first frame must request CTS"
            );
            if after_block {
                send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 0x30, 4, 5, 0, 0, 0, 0, 0])?;
                for sequence in 1..=4 {
                    let expected_event = if sequence == 4 {
                        Event::FlowControlNeeded
                    } else {
                        Event::Pending
                    };
                    check_eq!(
                        receive_can(&mut session, &[0x20 | sequence, 4, 5, 6, 7, 8, 9, 10]),
                        Ok(expected_event),
                        "CTS follows the fourth consecutive frame, received {sequence}"
                    );
                }
            }
            let expected = if after_block {
                [0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 0x24, 4, 5, 6, 7, 8, 9, 10]
            } else {
                [
                    0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 0x10, 67, 0x62, 0xF1, 0x9E, 1, 2, 3,
                ]
            };
            check_eq!(session.evidence().1, expected);
            send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 0x30, 4, 5, 0, 0, 0, 0, 0])?;
            check_eq!(session.evidence(), (EvidenceKind::Envelope, &expected[..]));
            check_eq!(session.response_bytes(), Some(67));
            check_eq!(session.tick(EPOCH, 2010), Err(Error::Timeout));
            check_eq!(session.evidence().1, expected);
            check_eq!(session.response_bytes(), Some(67));
            check_eq!(session.next_request(EPOCH, 2010, true).err(), Some(Error::Timeout));
        }
        Ok(())
    }

    /// Returns unit if the sole initial permit is the fixed voltage query.
    ///
    /// # Errors
    ///
    /// Reports a missing, duplicated or altered voltage query.
    #[test]
    fn explicit_start_only_grants_fixed_voltage_query() -> Result<(), String> {
        let mut session = Session::new();
        session.start(EPOCH, 10, true).checked()?;
        let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
        check_eq!(request.bytes(), &[0x1F, 0x12, 0, 0]);
        check!(session.next_request(EPOCH, 10, true).checked()?.is_none());
        Ok(())
    }

    /// Runs the real permit and completion boundary, asserting an independently specified wire frame.
    ///
    /// Advances `session` at 10 ms and returns unit after comparing all `expected` bytes.
    ///
    /// # Errors
    ///
    /// Reports a missing permit, different request bytes or a refused submission.
    fn send(
        session: &mut Session,
        expected: &[u8],
    ) -> Result<(), String> {
        let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
        check_eq!(request.bytes(), expected);
        let token = request.token();
        session.mark_attempt(token, 10).checked()?;
        session.validate(token, 10).checked()?;
        session.sent(token, 10).checked()?;
        Ok(())
    }

    /// Returns the owner after a complete voltage exchange at boot time `at_ms` in
    /// the operation that started at 10 ms. OPEN still needs its sole permit.
    ///
    /// # Errors
    ///
    /// Reports a rejected setup or mismatched voltage request or response.
    fn ready_to_open(at_ms: u64) -> Result<Session, String> {
        let mut session = Session::new();
        session.start(EPOCH, 10, true).checked()?;
        let voltage = session.next_request(EPOCH, at_ms, true).checked()?.checked()?;
        check_eq!(voltage.bytes(), &[0x1F, 0x12, 0, 0]);
        session.mark_attempt(voltage.token(), at_ms).checked()?;
        session.validate(voltage.token(), at_ms).checked()?;
        session.sent(voltage.token(), at_ms).checked()?;
        check_eq!(
            session.receive(EPOCH, at_ms, &[0x1F, 0x92, 0, 2, 0x35, 0xE8]),
            Ok(Event::Voltage(13800))
        );
        Ok(session)
    }

    /// Returns unit when OPEN waits from issuance, preserving the original send
    /// bound, the whole-run limit and a single permit even across fragmented replies.
    ///
    /// # Errors
    ///
    /// Reports an incorrect deadline, local effect, response or follow-up permit.
    #[test]
    fn open_reply_window_is_anchored_to_the_only_permit() -> Result<(), String> {
        for reply_ms in [5_009, 5_010, 5_011] {
            let mut session = ready_to_open(10)?;
            let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
            check_eq!(request.bytes(), &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0]);
            check_eq!(session.deadline_ms(), Some(2_010));
            session.mark_attempt(request.token(), 11).checked()?;
            session.sent(request.token(), 2_009).checked()?;
            check_eq!(session.deadline_ms(), Some(5_010));
            check!(session.next_request(EPOCH, 2_010, true).checked()?.is_none());
            check_eq!(session.receive(EPOCH, 4_999, &[0x1F, 0xB0]), Ok(Event::Pending));
            check_eq!(session.deadline_ms(), Some(5_010));
            let result = session.receive(EPOCH, reply_ms, &[0, 1, 7]);
            let next = session.next_request(EPOCH, reply_ms, true);
            if reply_ms < 5_010 {
                check_eq!(result, Ok(Event::Opened(7)));
                check_eq!(
                    next.checked()?.checked()?.bytes().get(..5),
                    Some(&[0x1F, 0x34, 0, 15, 7][..])
                );
                check_eq!(session.deadline_ms(), Some(7_009));
            } else {
                check_eq!(result, Err(Error::Timeout));
                check_eq!(session.evidence().1, &[0x1F, 0xB0]);
                check_eq!(next.err(), Some(Error::Timeout));
                check_eq!(session.deadline_ms(), None);
            }
        }
        let mut capped = ready_to_open(77_000)?;
        let open = capped.next_request(EPOCH, 77_000, true).checked()?.checked()?;
        capped.mark_attempt(open.token(), 77_000).checked()?;
        check_eq!(capped.deadline_ms(), Some(79_000));
        capped.sent(open.token(), 77_001).checked()?;
        check_eq!(capped.deadline_ms(), Some(80_010));
        check_eq!(capped.tick(EPOCH, 80_010), Err(Error::Timeout));
        Ok(())
    }

    /// Returns unit if a stalled or late OPEN write never authorizes a response or resend.
    ///
    /// # Errors
    ///
    /// Reports an incorrect submission state or a renewed deadline.
    #[test]
    fn open_send_still_expires_at_two_seconds() -> Result<(), String> {
        for late_completion in [false, true] {
            let mut session = ready_to_open(10)?;
            let open = session.next_request(EPOCH, 10, true).checked()?.checked()?;
            session.mark_attempt(open.token(), 20).checked()?;
            check_eq!(session.deadline_ms(), Some(2_010));
            let expected = if late_completion {
                check_eq!(session.sent(open.token(), 2_010), Err(Error::Timeout));
                SendState::LocallyComplete
            } else {
                check_eq!(session.tick(EPOCH, 2_010), Err(Error::Timeout));
                SendState::InFlightUnknown
            };
            check_eq!(session.submission().checked()?.state, expected);
            check_eq!(session.next_request(EPOCH, 2_011, true).err(), Some(Error::Timeout));
        }
        Ok(())
    }

    /// Admits the real setup sequence, detecting protocol05, broad arbitration or handle substitution.
    /// Returns a session awaiting the first F186 reply.
    ///
    /// # Errors
    ///
    /// Reports an unexpected voltage, handle, arbitration or first read.
    fn configured() -> Result<Session, String> {
        let mut session = ready_to_open(10)?;
        send(&mut session, &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0])?;
        check_eq!(
            session.receive(EPOCH, 10, &[0x1F, 0xB0, 0, 1, 0x2A]),
            Ok(Event::Opened(0x2A))
        );
        send(
            &mut session,
            &[
                0x1F, 0x34, 0, 15, 0x2A, 0, 0, 7, 0xE0, 0, 0, 0, 7, 0xE8, 0, 0, 7, 0xFF, 0,
            ],
        )?;
        check_eq!(session.receive(EPOCH, 10, &[0x1F, 0x80, 0, 0]), Ok(Event::Configured));
        send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 3, 0x22, 0xF1, 0x86, 0, 0, 0, 0])?;
        Ok(session)
    }

    /// Returns unit if the exact F186 response grants only the first follow-up DID.
    ///
    /// # Errors
    ///
    /// Reports a rejected session reply or incorrect next request.
    #[test]
    fn default_session_reply_gates_next_literal_read() -> Result<(), String> {
        let mut session = configured()?;
        let event = session.receive(
            EPOCH,
            10,
            &[
                0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 4, 0x62, 0xF1, 0x86, 1, 0, 0, 0,
            ],
        );
        check_eq!(
            event,
            Ok(Event::ReadComplete {
                id: ReadId::ActiveSession,
                status: ReadStatus::Positive
            })
        );
        check_eq!(session.read_data(), &[1]);
        send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 3, 0x22, 0xF1, 0x9E, 0, 0, 0, 0])?;
        Ok(())
    }

    /// Returns a real session awaiting the first identity read after exact default-session admission.
    ///
    /// # Errors
    ///
    /// Reports a failed F186 gate or a different identity request.
    fn identity_read() -> Result<Session, String> {
        let mut session = configured()?;
        check_eq!(
            session.receive(
                EPOCH,
                10,
                &[
                    0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 4, 0x62, 0xF1, 0x86, 1, 0, 0, 0,
                ],
            ),
            Ok(DEFAULT_SESSION),
            "padded F186 reply must confirm the default session"
        );
        send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 3, 0x22, 0xF1, 0x9E, 0, 0, 0, 0])?;
        Ok(session)
    }

    /// Wraps synthetic DLC1..8 `data` in the fixed matching response envelope for `session`.
    /// Returns its receive event at 10 ms.
    ///
    /// # Errors
    ///
    /// Rejects excess data or propagates the actual protocol error.
    fn receive_can(
        session: &mut Session,
        data: &[u8],
    ) -> Result<Event, Error> {
        let mut bytes = [0_u8; 18];
        let (header, body) = bytes.split_at_mut(10);
        let count = u8::try_from(data.len()).map_err(|_size| Error::Capacity)?;
        let target = body.get_mut(..data.len()).ok_or(Error::Capacity)?;
        header.copy_from_slice(&[0x1F, 0xB2, 0, 6_u8.strict_add(count), 0x2A, 0, 0, 7, 0xE8, 0]);
        target.copy_from_slice(data);
        session.receive(
            EPOCH,
            10,
            bytes.get(..10_usize.strict_add(data.len())).ok_or(Error::Capacity)?,
        )
    }

    /// Returns unit if a refusal or nondefault session admits only matching CLOSE.
    ///
    /// # Errors
    ///
    /// Reports any command except matching CLOSE after a refusal or a different session.
    #[test]
    fn session_denial_only_allows_matching_fresh_handle_close() -> Result<(), String> {
        for state in [0, 2, 3, 0xFF] {
            let mut session = configured()?;
            check_eq!(
                receive_can(&mut session, &[4, 0x62, 0xF1, 0x86, state]),
                Ok(Event::ReadComplete {
                    id: ReadId::ActiveSession,
                    status: ReadStatus::SessionNotDefault
                })
            );
            send(&mut session, &[0x1F, 0x31, 0, 1, 0x2A])?;
            check_eq!(
                session.receive(EPOCH, 10, &[0x1F, 0xB1, 0, 1, 0x2A]),
                Ok(Event::Finished)
            );
            check!(session.next_request(EPOCH, 10, true).checked()?.is_none());
        }
        let mut session = configured()?;
        check_eq!(
            receive_can(&mut session, &[3, 0x7F, 0x22, 0x31]),
            Ok(Event::ReadComplete {
                id: ReadId::ActiveSession,
                status: ReadStatus::Negative(0x31)
            })
        );
        check!(session.read_data().is_empty());
        send(&mut session, &[0x1F, 0x31, 0, 1, 0x2A])?;
        check_eq!(session.receive(EPOCH, 10, &[0x1F, 0xB1, 0, 1, 0x2B]), Err(Error::Frame));
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
        Ok(())
    }

    /// Returns unit if all 28 requests, padding and final close match the fixed transcript.
    ///
    /// # Errors
    ///
    /// Compares every emitted frame and DID against the independent literal sequence.
    #[test]
    fn entire_negative_collection_has_exact_closed_outbound_trace() -> Result<(), String> {
        let mut session = configured()?;
        check_eq!(
            receive_can(&mut session, &[4, 0x62, 0xF1, 0x86, 1]),
            Ok(DEFAULT_SESSION),
            "confirm the default session before issuing the next read"
        );
        let dids: [u16; 27] = [
            0xF19E, 0xF1A2, 0xF187, 0xF189, 0xF191, 0xF1A3, 0xF197, 0xF1AD, 0x39C0, 0x13CA, 0x202F, 0x11CD, 0x1001,
            0x14A6, 0x10C0, 0x2006, 0x200A, 0x200B, 0x200C, 0x200D, 0x2029, 0x202A, 0x2065, 0x293E, 0x293F, 0x29BF,
            0xF40F,
        ];
        for (index, did) in dids.into_iter().enumerate() {
            let [hi, lo] = did.to_be_bytes();
            send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 3, 0x22, hi, lo, 0, 0, 0, 0])?;
            check_eq!(
                receive_can(&mut session, &[3, 0x7F, 0x22, 0x31]),
                Ok(Event::ReadComplete {
                    id: *ReadId::ALL.get(index.strict_add(1)).checked()?,
                    status: ReadStatus::Negative(0x31)
                })
            );
        }
        send(&mut session, &[0x1F, 0x31, 0, 1, 0x2A])?;
        check_eq!(
            session.receive(EPOCH, 10, &[0x1F, 0xB1, 0, 1, 0x2A]),
            Ok(Event::Finished)
        );
        check!(session.finished());
        check!(session.next_request(EPOCH, 10, true).checked()?.is_none());
        Ok(())
    }

    /// Returns unit if no foreign frame, unsupported flag or generic ACK can authorize CTS.
    ///
    /// # Errors
    ///
    /// Fails if corrupted evidence issues a permit or loses the first fault.
    #[test]
    fn hostile_receive_bytes_cannot_authorize_flow_control_or_cleanup() -> Result<(), String> {
        let valid = [
            0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3,
        ];
        for (offset, value) in [
            (0, 0),
            (1, 0xB3),
            (2, 1),
            (3, 15),
            (4, 0x2B),
            (5, 0x80),
            (8, 0xE9),
            (9, 1),
            (10, 0x20),
            (11, 68),
            (11, 7),
            (12, 0x63),
            (13, 0xF2),
            (14, 0x9F),
        ] {
            let mut session = identity_read()?;
            let mut bytes = valid;
            *bytes.get_mut(offset).checked()? = value;
            // Declared-long envelopes may wait for more bytes, but cannot issue a permit.
            let result = session.receive(EPOCH, 10, &bytes);
            if result == Ok(Event::Pending) {
                check_eq!(
                    session.tick(EPOCH, 2010),
                    Err(Error::Timeout),
                    "incomplete envelope at offset {offset}"
                );
            } else {
                check!(result.is_err(), "offset {offset}");
            }
            check_eq!(
                session.next_request(EPOCH, 10, true).err(),
                session.fault(),
                "offset {offset}"
            );
            check!(session.fault().is_some());
        }
        let mut session = identity_read()?;
        check_eq!(session.receive(EPOCH, 10, &[0x1F, 0x80, 0, 0]), Err(Error::Frame));
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
        Ok(())
    }

    /// Returns unit if continuations require local CTS completion and preserve a short final frame.
    ///
    /// # Errors
    ///
    /// Reports early acceptance or a mismatch in the reassembled identity bytes.
    #[test]
    fn bounded_correlated_multiframe_requires_local_cts_completion() -> Result<(), String> {
        let mut early = identity_read()?;
        check_eq!(
            receive_can(&mut early, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
            Ok(Event::FlowControlNeeded)
        );
        check_eq!(receive_can(&mut early, &[0x21, 4, 5, 6, 7]), Err(Error::State));
        check_eq!(early.next_request(EPOCH, 10, true).err(), Some(Error::State));

        let mut session = identity_read()?;
        check_eq!(
            receive_can(&mut session, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
            Ok(Event::FlowControlNeeded)
        );
        send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 0x30, 4, 5, 0, 0, 0, 0, 0])?;
        check_eq!(
            receive_can(&mut session, &[0x21, 4, 5, 6, 7]),
            Ok(Event::ReadComplete {
                id: ReadId::OdxIdentifier,
                status: ReadStatus::Positive
            })
        );
        check_eq!(session.read_data(), &[1, 2, 3, 4, 5, 6, 7]);
        check_eq!(
            session.evidence(),
            (
                EvidenceKind::DiagnosticPayload,
                &[0x62, 0xF1, 0x9E, 1, 2, 3, 4, 5, 6, 7][..]
            )
        );
        Ok(())
    }

    /// Returns unit if three bounded CTS permits suffice for a full 64-byte identity.
    ///
    /// # Errors
    ///
    /// Reports missing CTS boundaries or an incorrect response length or payload.
    #[test]
    fn maximum_response_has_three_fixed_cts_and_sixty_four_data_bytes() -> Result<(), String> {
        let mut session = identity_read()?;
        check_eq!(
            receive_can(&mut session, &[0x10, 67, 0x62, 0xF1, 0x9E, 0xA5, 0xA5, 0xA5]),
            Ok(Event::FlowControlNeeded)
        );
        check_eq!(session.response_bytes(), Some(67));
        let mut remaining = 61_usize;
        let mut sequence = 1_u8;
        let mut controls = 0_u8;
        loop {
            send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 0x30, 4, 5, 0, 0, 0, 0, 0])?;
            controls = controls.strict_add(1);
            for _ in 0..4_u8 {
                let count = remaining.min(7);
                let mut cf = [0xA5; 8];
                cf[0] = 0x20 | sequence;
                sequence = sequence.strict_add(1);
                remaining = remaining.strict_sub(count);
                let event = receive_can(&mut session, cf.get(..=count).checked()?).checked()?;
                if remaining == 0 {
                    check_eq!(
                        event,
                        Event::ReadComplete {
                            id: ReadId::OdxIdentifier,
                            status: ReadStatus::Positive
                        }
                    );
                    check_eq!(controls, 3_u8);
                    check_eq!(session.read_data(), &[0xA5; 64]);
                    return Ok(());
                }
                check_eq!(
                    event,
                    if sequence & 3 == 1 {
                        Event::FlowControlNeeded
                    } else {
                        Event::Pending
                    }
                );
            }
        }
    }

    /// Returns unit if NRC78 cannot renew the deadline, authorize retransmission or imply success.
    ///
    /// # Errors
    ///
    /// Reports deadline extension, a new permit or an incorrect pending count.
    #[test]
    fn pending_is_bounded_waiting_without_new_permits() -> Result<(), String> {
        let mut session = configured()?;
        for _ in 0..3_u8 {
            check_eq!(receive_can(&mut session, &[3, 0x7F, 0x22, 0x78]), Ok(Event::Pending));
            check!(session.next_request(EPOCH, 10, true).checked()?.is_none());
            check_eq!(session.deadline_ms(), Some(2010));
        }
        check_eq!(
            receive_can(&mut session, &[3, 0x7F, 0x22, 0x78]),
            Err(Error::PendingLimit)
        );
        check_eq!(session.pending_count(), 4);
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::PendingLimit));
        Ok(())
    }

    /// Returns unit if cancellation preserves unknown-send evidence and revokes the permit.
    ///
    /// # Errors
    ///
    /// Reports lost submission state or reused authority after cancellation or refusal.
    #[test]
    fn cancellation_capacity_and_token_errors_never_retry() -> Result<(), String> {
        for attempted in [false, true] {
            let mut session = Session::new();
            session.start(EPOCH, 10, true).checked()?;
            let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
            let token = request.token();
            if attempted {
                session.mark_attempt(token, 10).checked()?;
            }
            check_eq!(session.cancel(EPOCH, 11), Err(Error::Cancelled));
            check_eq!(
                session.submission().checked()?.state,
                if attempted {
                    SendState::InFlightUnknown
                } else {
                    SendState::NotAttempted
                }
            );
            check_eq!(session.validate(token, 12), Err(Error::Cancelled));
            check_eq!(session.sent(token, 12), Err(Error::Cancelled));
            check_eq!(session.next_request(EPOCH, 12, true).err(), Some(Error::Cancelled));
        }
        let mut session = Session::new();
        check_eq!(session.start(EPOCH, 10, false), Err(Error::Capacity));
        check_eq!(session.start(EPOCH, 10, true), Err(Error::Capacity));
        let mut revoked = Session::new();
        revoked.start(EPOCH, 10, true).checked()?;
        check_eq!(revoked.next_request(EPOCH, 10, false).err(), Some(Error::Capacity));
        check_eq!(revoked.next_request(EPOCH, 10, true).err(), Some(Error::Capacity));
        let mut current = configured()?;
        let wrong = Epoch { operation: 2, ..EPOCH };
        check_eq!(current.receive(wrong, u64::MAX, &[0]), Err(Error::Stale));
        check_eq!(current.fault(), None);
        check_eq!(
            receive_can(&mut current, &[4, 0x62, 0xF1, 0x86, 1]),
            Ok(DEFAULT_SESSION),
            "confirm the default current before issuing the next read"
        );
        Ok(())
    }

    /// Returns unit if fragment, suffix, clock reversal and timeout cases preserve the first evidence.
    ///
    /// # Errors
    ///
    /// Fails on changed fragment, timeout or retained evidence behavior.
    #[test]
    fn framing_and_time_fail_closed_with_original_evidence() -> Result<(), String> {
        for split in 1..6 {
            let mut session = Session::new();
            session.start(EPOCH, 10, true).checked()?;
            send(&mut session, &[0x1F, 0x12, 0, 0])?;
            let bytes = [0x1F, 0x92, 0, 2, 0, 0];
            let (prefix, suffix) = bytes.split_at_checked(split).checked()?;
            check_eq!(session.receive(EPOCH, 10, prefix), Ok(Event::Pending));
            check_eq!(session.receive(EPOCH, 10, suffix), Ok(Event::Voltage(0)));
        }
        let mut session = configured()?;
        let raw = [0x1F, 0xB2, 0, 14, 0x2A, 0, 0];
        check_eq!(session.receive(EPOCH, 10, &raw), Ok(Event::Pending));
        check_eq!(session.tick(EPOCH, 2010), Err(Error::Timeout));
        check_eq!(session.evidence(), (EvidenceKind::Envelope, &raw[..]));
        check_eq!(session.cancel(EPOCH, 2011), Err(Error::Timeout));
        let mut extra = configured()?;
        check_eq!(
            extra.receive(
                EPOCH,
                10,
                &[
                    0x1F, 0xB2, 0, 14, 0x2A, 0, 0, 7, 0xE8, 0, 4, 0x62, 0xF1, 0x86, 1, 0, 0, 0, 0x1F
                ]
            ),
            Err(Error::Frame)
        );
        check_eq!(extra.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
        let mut reversed_clock = configured()?;
        check_eq!(reversed_clock.tick(EPOCH, 9), Err(Error::Clock));
        let mut overflowing = Session::new();
        check_eq!(overflowing.start(EPOCH, u64::MAX, true), Err(Error::Clock));
        Ok(())
    }

    /// Returns unit if a stale, repeated or late completion cannot renew authority.
    ///
    /// # Errors
    ///
    /// Reports a permit restored by stale or late completion.
    #[test]
    fn writer_completion_cannot_restore_expired_or_consumed_authority() -> Result<(), String> {
        let mut session = Session::new();
        session.start(EPOCH, 10, true).checked()?;
        let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
        let token = request.token();
        session.mark_attempt(token, 10).checked()?;
        check_eq!(session.sent(token, 2010), Err(Error::Timeout));
        check_eq!(session.submission().checked()?.state, SendState::LocallyComplete);
        check_eq!(session.submission().checked()?.completed_at_ms, Some(2010));
        check_eq!(session.next_request(EPOCH, 2011, true).err(), Some(Error::Timeout));

        let mut duplicate = Session::new();
        duplicate.start(EPOCH, 10, true).checked()?;
        let prior_request = duplicate.next_request(EPOCH, 10, true).checked()?.checked()?;
        let prior_token = prior_request.token();
        duplicate.mark_attempt(prior_token, 10).checked()?;
        duplicate.sent(prior_token, 10).checked()?;
        check_eq!(
            duplicate.receive(EPOCH, 10, &[0x1F, 0x92, 0, 2, 0, 0]),
            Ok(Event::Voltage(0)),
            "zero millivolts must remain an explicit reading"
        );
        let second = duplicate.next_request(EPOCH, 10, true).checked()?.checked()?;
        check_eq!(duplicate.sent(prior_token, u64::MAX), Err(Error::Stale));
        check_eq!(duplicate.fault(), None);
        check_eq!(duplicate.submission().checked()?.state, SendState::NotAttempted);
        duplicate.mark_attempt(second.token(), 10).checked()?;
        duplicate.sent(second.token(), 10).checked()?;
        check_eq!(duplicate.sent(second.token(), 10), Err(Error::State));
        check_eq!(duplicate.next_request(EPOCH, 10, true).err(), Some(Error::State));
        Ok(())
    }

    /// Returns unit if cancellation, duplicates and incorrect sequences revoke further CTS.
    ///
    /// # Errors
    ///
    /// Reports unexpected continuation or retry after malformed frames or cancellation.
    #[test]
    fn segmented_errors_revoke_all_followup_bytes() -> Result<(), String> {
        for invalid in [
            [0x22, 4, 5, 6, 7, 0, 0, 0],
            [0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3],
            [4, 0x62, 0xF1, 0x9E, 1, 0, 0, 0],
        ] {
            let mut session = identity_read()?;
            check_eq!(
                receive_can(&mut session, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
                Ok(Event::FlowControlNeeded),
                "a matching first frame must request CTS"
            );
            send(&mut session, &[0x1F, 0x33, 0, 9, 0x2A, 0x30, 4, 5, 0, 0, 0, 0, 0])?;
            check_eq!(receive_can(&mut session, &invalid), Err(Error::Diagnostic));
            check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Diagnostic));
        }
        let mut session = identity_read()?;
        check_eq!(
            receive_can(&mut session, &[0x10, 10, 0x62, 0xF1, 0x9E, 1, 2, 3]),
            Ok(Event::FlowControlNeeded),
            "a matching first frame must request CTS"
        );
        let request = session.next_request(EPOCH, 10, true).checked()?.checked()?;
        session.mark_attempt(request.token(), 10).checked()?;
        check_eq!(session.cancel(EPOCH, 10), Err(Error::Cancelled));
        check_eq!(session.submission().checked()?.state, SendState::InFlightUnknown);
        check_eq!(session.sent(request.token(), 10), Err(Error::Cancelled));
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Cancelled));
        Ok(())
    }

    /// Returns unit if a fresh zero handle survives OPEN through CLOSE without substitution.
    ///
    /// # Errors
    ///
    /// Reports any substituted handle during setup, read or close.
    #[test]
    fn fresh_zero_handle_is_scoped_like_every_other_handle() -> Result<(), String> {
        let mut session = Session::new();
        session.start(EPOCH, 10, true).checked()?;
        send(&mut session, &[0x1F, 0x12, 0, 0])?;
        check_eq!(
            session.receive(EPOCH, 10, &[0x1F, 0x92, 0, 2, 0, 0]),
            Ok(Event::Voltage(0)),
            "zero millivolts must remain an explicit reading"
        );
        send(&mut session, &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0])?;
        check_eq!(
            session.receive(EPOCH, 10, &[0x1F, 0xB0, 0, 1, 0]),
            Ok(Event::Opened(0)),
            "a fresh zero handle is valid"
        );
        send(
            &mut session,
            &[0x1F, 0x34, 0, 15, 0, 0, 0, 7, 0xE0, 0, 0, 0, 7, 0xE8, 0, 0, 7, 0xFF, 0],
        )?;
        check_eq!(
            session.receive(EPOCH, 10, &[0x1F, 0x80, 0, 0]),
            Ok(Event::Configured),
            "configuration must finish before the first read"
        );
        send(&mut session, &[0x1F, 0x33, 0, 9, 0, 3, 0x22, 0xF1, 0x86, 0, 0, 0, 0])?;
        check_eq!(
            session.receive(
                EPOCH,
                10,
                &[0x1F, 0xB2, 0, 10, 0, 0, 0, 7, 0xE8, 0, 3, 0x7F, 0x22, 0x31]
            ),
            Ok(Event::ReadComplete {
                id: ReadId::ActiveSession,
                status: ReadStatus::Negative(0x31)
            })
        );
        send(&mut session, &[0x1F, 0x31, 0, 1, 0])?;
        check_eq!(session.receive(EPOCH, 10, &[0x1F, 0xB1, 0, 1, 0]), Ok(Event::Finished));
        Ok(())
    }

    /// Returns unit if remote failures retain the bounded prefix without retries or overflow CTS.
    ///
    /// # Errors
    ///
    /// Reports changed prefix, negative response or overflow behavior.
    #[test]
    fn bounded_raw_faults_preserve_prefix_and_never_send_overflow() -> Result<(), String> {
        let mut session = identity_read()?;
        let mut bytes = [0x55; 246];
        bytes[..4].copy_from_slice(&[0x1F, 0xB2, 0, 242]);
        check_eq!(session.receive(EPOCH, 10, &bytes), Err(Error::Frame));
        check_eq!(session.evidence().1, &bytes[..245]);
        check_eq!(session.next_request(EPOCH, 10, true).err(), Some(Error::Frame));
        for kind in [0xE0, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xEF] {
            let mut remote = configured()?;
            let response = [0x1F, kind, 0, 2, 0xAA, 0xBB];
            check_eq!(remote.receive(EPOCH, 10, &response), Err(Error::Remote(kind)));
            check_eq!(remote.evidence().1, response);
            check_eq!(remote.next_request(EPOCH, 10, true).err(), Some(Error::Remote(kind)));
        }
        let mut excess = identity_read()?;
        check_eq!(
            receive_can(&mut excess, &[0x11, 0, 0x62, 0xF1, 0x9E, 1, 2, 3]),
            Err(Error::Diagnostic)
        );
        check_eq!(excess.next_request(EPOCH, 10, true).err(), Some(Error::Diagnostic));
        Ok(())
    }
}
