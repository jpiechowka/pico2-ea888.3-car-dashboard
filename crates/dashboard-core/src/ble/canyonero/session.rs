//! Single-flight identity lifecycle; hardware ownership stays with the caller.

use core::fmt;

use super::{DecodeStatus, FrameDecoder};

/// Selected-peer connection budget in milliseconds.
const CONNECT_MS: u64 = 8_000;
/// Fresh standard inventory and MTU-exchange budget in milliseconds.
const DISCOVERY_MS: u64 = 30_000;
/// Transport admission budget in milliseconds, allowing four bounded three-second reads.
const PARAMETERS_MS: u64 = 15_000;
/// `CoC` establishment budget in milliseconds.
const OPEN_MS: u64 = 5_000;
/// INFO submission budget in milliseconds, including all backpressure.
const SEND_MS: u64 = 2_000;
/// Whole reply assembly budget in milliseconds; received bytes do not extend it.
const REPLY_MS: u64 = 2_000;
/// Normal link cleanup budget in milliseconds.
const CLEANUP_MS: u64 = 5_000;
/// Explicit collector's post-INFO allowance, including admission, collection and cleanup.
const COLLECTION_CLOSING_MS: u64 = 90_000;

/// Identity of one operation on one link; owner-assigned counters never wrap.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Rejected, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(
///         Epoch {
///             operation: 0,
///             ..epoch
///         },
///         0
///     ),
///     Err(Rejected::InvalidEpoch),
///     "zero operation"
/// );
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch {
    /// Nonzero connection generation, strictly increasing for each start.
    pub connection: u64,
    /// Nonzero operation generation, strictly increasing for each start.
    pub operation: u64,
    /// Maintenance generation, nondecreasing across starts.
    pub maintenance: u64,
}

/// Current lifecycle stage, not a claim of transport interoperability.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Connected),
///     Ok(Stage::Discovering),
///     "begin fresh inventory"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// No attempt has been started.
    Idle,
    /// Owner is connecting to its explicitly selected peer.
    Connecting,
    /// Owner is discovering fresh service endpoints.
    Discovering,
    /// Owner is validating and recording source/observed transport parameters.
    TransportParameters,
    /// Owner is opening the selected `CoC`.
    OpeningCoc,
    /// One INFO request may be taken and sent, including backpressure time.
    SendingInfo,
    /// Whole INFO request was submitted and a reply is pending.
    AwaitingInfo,
    /// Owner must finish channel/link cleanup, optionally after its explicitly reserved
    /// collector window; identity is not yet success.
    Closing,
    /// Attempt ended; inspect outcome and cleanup separately.
    Finished,
}

/// Confirmed hardware-owner cleanup observation; submission alone is insufficient.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{
///     CleanupOutcome,
///     CleanupResult,
///     Epoch,
///     Event,
///     Session,
///     Stage,
/// };
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Cancel),
///     Ok(Stage::Closing),
///     "cancel requires teardown"
/// );
/// assert_eq!(
///     session.event(epoch, 2, Event::CleanupComplete(CleanupResult::Clean)),
///     Ok(Stage::Finished),
///     "confirm normal idle"
/// );
/// assert_eq!(session.cleanup(), CleanupOutcome::Clean, "cleanup receipt");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupResult {
    /// All operation I/O is stopped and the connection is confirmed normally idle.
    Clean,
    /// Cleanup failed or link termination was abnormal.
    Failed,
}

/// Latest cleanup observation, independent of the first operation fault.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{CleanupOutcome, Epoch, Event, Rejected, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Cancel),
///     Ok(Stage::Closing),
///     "cancel requires teardown"
/// );
/// assert_eq!(
///     session.event(epoch, 5001, Event::Tick),
///     Err(Rejected::Faulted),
///     "cleanup deadline"
/// );
/// assert_eq!(
///     session.cleanup(),
///     CleanupOutcome::TimedOut,
///     "missing receipt"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupOutcome {
    /// No cleanup confirmation has arrived.
    Pending,
    /// Owner confirmed normal idle completion, possibly after a timeout fault.
    Clean,
    /// Owner reported abnormal or failed cleanup.
    Failed,
    /// Deadline elapsed without a cleanup observation; late confirmation may replace this.
    TimedOut,
}

/// Hardware error namespace; the optional code retains its original domain.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{TransportDomain, TransportFault};
/// let error = TransportFault {
///     domain: TransportDomain::L2cap,
///     code: None,
///     partial_send: false,
/// };
/// assert_eq!(
///     error.domain,
///     TransportDomain::L2cap,
///     "preserve the channel error domain"
/// );
/// assert_eq!(error.code, None, "no invented status");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportDomain {
    /// Controller or HCI status/reason.
    Hci,
    /// GATT/ATT discovery or access error.
    Att,
    /// L2CAP refusal, channel or credit error.
    L2cap,
    /// Host adapter failure without a standardized wire status.
    Local,
}

/// Transport failure evidence supplied by the I/O owner, without invented codes.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{
///     Epoch,
///     Event,
///     Reason,
///     Session,
///     Stage,
///     TransportDomain,
///     TransportFault,
/// };
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// let error = TransportFault {
///     domain: TransportDomain::Hci,
///     code: None,
///     partial_send: false,
/// };
/// assert_eq!(
///     session.event(epoch, 1, Event::TransportFailed(error)),
///     Ok(Stage::Closing),
///     "link failure requires cleanup"
/// );
/// assert_eq!(
///     session.fault().map(|fault| fault.reason),
///     Some(Reason::Transport(error)),
///     "retain transport details"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportFault {
    /// Namespace in which code is interpreted.
    pub domain: TransportDomain,
    /// Actual status when observed; None means unavailable.
    pub code: Option<u16>,
    /// True if some INFO bytes might already have been submitted before failure.
    pub partial_send: bool,
}

/// First failure reason; all reasons prohibit another request on this attempt.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, Reason, Rejected, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 8000, Event::Tick),
///     Err(Rejected::Faulted),
///     "connection expiry"
/// );
/// assert_eq!(
///     session.fault().map(|fault| fault.reason),
///     Some(Reason::TimedOut),
///     "inclusive deadline"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Decoder rejected the received frame or end-of-stream truncation.
    Protocol(
        /// Exact first decoder error.
        super::DecodeError,
    ),
    /// Current whole-stage deadline was reached, including equality.
    TimedOut,
    /// Supplied monotonic milliseconds decreased within this attempt.
    TimeReversed,
    /// A new absolute deadline could not be represented in u64 milliseconds.
    ClockOverflow,
    /// Operator cancelled this attempt.
    Cancelled,
    /// Maintenance parking invalidated this attempt.
    Parked,
    /// Owner reported an I/O or link failure.
    Transport(
        /// Original domain, optional code and partial-send evidence.
        TransportFault,
    ),
    /// Same-epoch event violated the ordered lifecycle.
    UnexpectedEvent,
    /// A zero-byte `CoC` SDU arrived; this is distinct from stream EOF.
    UnexpectedEmptySdu,
    /// Stream ended before both a complete reply and whole-send completion were observed.
    Eof,
    /// Normal cleanup was not confirmed by its deadline.
    CleanupTimedOut,
    /// Owner reported cleanup failure or abnormal termination.
    CleanupFailed,
}

/// Stable first fault with the stage/time at which it occurred.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, Fault, Reason, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Cancel),
///     Ok(Stage::Closing),
///     "cancel requires teardown"
/// );
/// assert_eq!(
///     session.fault(),
///     Some(Fault {
///         stage: Stage::Connecting,
///         at_ms: 1,
///         reason: Reason::Cancelled
///     }),
///     "preserve the first failure"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    /// Stage before transition into cleanup.
    pub stage: Stage,
    /// First failure, never replaced by later cleanup errors.
    pub reason: Reason,
    /// Supplied monotonic milliseconds of observation, including a backward value if faulty.
    pub at_ms: u64,
}

/// Final application outcome; transport and cleanup details remain separately inspectable.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{
///     CleanupResult,
///     Epoch,
///     Event,
///     Fault,
///     Outcome,
///     Reason,
///     Session,
///     Stage,
/// };
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Cancel),
///     Ok(Stage::Closing),
///     "cancel requires teardown"
/// );
/// assert_eq!(
///     session.event(epoch, 2, Event::CleanupComplete(CleanupResult::Clean)),
///     Ok(Stage::Finished),
///     "confirm normal idle"
/// );
/// assert!(
///     matches!(
///         session.outcome(),
///         Some(Outcome::Failed(Fault {
///             reason: Reason::Cancelled,
///             stage: Stage::Connecting,
///             at_ms: 1,
///         }))
///     ),
///     "clean teardown cannot undo cancellation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// One validated INFO and confirmed normal cleanup, with no earlier fault.
    Success,
    /// The first fault, even if normal cleanup later succeeds.
    Failed(
        /// First fault retained from the attempt.
        Fault,
    ),
}

/// Owner events; stale epochs cannot mutate state, clocks, bytes or outcome.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, Reason, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Park),
///     Ok(Stage::Closing),
///     "park requires teardown"
/// );
/// assert_eq!(
///     session.fault().map(|fault| fault.reason),
///     Some(Reason::Parked),
///     "maintenance invalidated this attempt"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Selected connection completed; fresh discovery starts.
    Connected,
    /// Fresh endpoint discovery completed; parameter admission starts.
    Discovered,
    /// Transport parameters were admitted and their provenance recorded by the owner.
    ParametersReady,
    /// Selected channel opened; one INFO request can be taken.
    ChannelOpened,
    /// All four INFO bytes were successfully submitted as one SDU.
    InfoSent,
    /// Operator cancellation; no subsequent request or reply is admitted.
    Cancel,
    /// Maintenance invalidation; reconnect is required after normal cleanup.
    Park,
    /// Terminal transport failure, including partial send or link loss.
    TransportFailed(
        /// Actual owner-observed failure details.
        TransportFault,
    ),
    /// Ordered receive stream ended; a partial frame fails explicitly.
    Eof,
    /// Actual cleanup observation, not merely close submission.
    CleanupComplete(
        /// Confirmed cleanup result.
        CleanupResult,
    ),
    /// Check whole-stage deadlines without extending them.
    Tick,
}

/// Rejection of a caller operation; Faulted means an attempt fault was recorded.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, Rejected, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// let stale = Epoch {
///     operation: 1,
///     ..epoch
/// };
/// assert_eq!(
///     session.event(stale, 500, Event::Cancel),
///     Err(Rejected::StaleEpoch),
///     "ignore stale cancellation"
/// );
/// assert_eq!(
///     session.stage(),
///     Stage::Connecting,
///     "stale event leaves the link active"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// Epoch differs from the currently owned attempt; no mutation occurred.
    StaleEpoch,
    /// Attempt is not in a stage that accepts this call.
    NotActive,
    /// A previous attempt still owns the link or awaits normal cleanup.
    CleanupUnconfirmed,
    /// New counters are zero, reused, decreased, maintenance went backwards, or start time decreased.
    InvalidEpoch,
    /// Previous connection or operation generation reached `u64::MAX`.
    EpochExhausted,
    /// This attempt already issued its one outbound request.
    RequestAlreadyTaken,
    /// A first fault was recorded or already prevents the operation.
    Faulted,
}

/// The INFO write permit must be consumed exactly once per operation epoch.
impl !Copy for InfoRequest {}

/// Affine outbound permit; only the four-byte INFO primitive can be constructed.
/// Owners must submit its bytes once in one SDU; extracting bytes is not I/O.
///
/// # Examples
///
/// Simulate owner events for a fresh channel. This example performs no I/O.
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Epoch, Event, InfoRequest, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// for (event, stage) in [
///     (Event::Connected, Stage::Discovering),
///     (Event::Discovered, Stage::TransportParameters),
///     (Event::ParametersReady, Stage::OpeningCoc),
///     (Event::ChannelOpened, Stage::SendingInfo),
/// ] {
///     assert_eq!(
///         session.event(epoch, 1, event),
///         Ok(stage),
///         "fresh setup event {event:?}"
///     );
/// }
/// let request = session.take_request(epoch, 1);
/// assert_eq!(
///     request.as_ref().map(|permit| InfoRequest::bytes(permit)),
///     Ok(&[0x1F, 0x11, 0, 0]),
///     "one fixed INFO frame"
/// );
/// ```
#[derive(Debug)]
pub struct InfoRequest {
    /// Operation identity returned with completion; no public constructor.
    epoch: Epoch,
}

impl InfoRequest {
    /// Returns the exact epoch that must accompany successful or failed submission.
    ///
    /// # Examples
    ///
    /// Simulate owner events for a fresh channel. This example performs no I/O.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, InfoRequest, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// for (event, stage) in [
    ///     (Event::Connected, Stage::Discovering),
    ///     (Event::Discovered, Stage::TransportParameters),
    ///     (Event::ParametersReady, Stage::OpeningCoc),
    ///     (Event::ChannelOpened, Stage::SendingInfo),
    /// ] {
    ///     assert_eq!(
    ///         session.event(epoch, 1, event),
    ///         Ok(stage),
    ///         "fresh setup event {event:?}"
    ///     );
    /// }
    /// let request = session.take_request(epoch, 1);
    /// assert_eq!(
    ///     request.map(|permit| InfoRequest::epoch(&permit)),
    ///     Ok(epoch),
    ///     "completion belongs to this epoch"
    /// );
    /// ```
    #[must_use = "retain this permit identity"]
    #[inline]
    pub const fn epoch(&self) -> Epoch { self.epoch }

    /// Returns the only supported application request, with a zero-length body.
    ///
    /// # Examples
    ///
    /// Simulate owner events for a fresh channel. This example performs no I/O.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, InfoRequest, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// for (event, stage) in [
    ///     (Event::Connected, Stage::Discovering),
    ///     (Event::Discovered, Stage::TransportParameters),
    ///     (Event::ParametersReady, Stage::OpeningCoc),
    ///     (Event::ChannelOpened, Stage::SendingInfo),
    /// ] {
    ///     assert_eq!(
    ///         session.event(epoch, 1, event),
    ///         Ok(stage),
    ///         "fresh setup event {event:?}"
    ///     );
    /// }
    /// let request = session.take_request(epoch, 1);
    /// assert_eq!(
    ///     request.as_ref().map(|permit| InfoRequest::bytes(permit)),
    ///     Ok(&[0x1F, 0x11, 0, 0]),
    ///     "one fixed INFO frame"
    /// );
    /// ```
    #[must_use = "use only the authorized INFO request"]
    #[inline]
    pub const fn bytes(&self) -> &'static [u8; 4] { &[0x1F, 0x11, 0, 0] }
}

/// One active operation and one decoder, retaining raw/partial evidence until restart.
///
/// Call start again only after confirmed normal cleanup, with newer generations.
/// I/O adapters must also isolate peers/handles and stop their tasks; tokens alone
/// do not cancel hardware or prove that a submitted close has completed.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{CleanupOutcome, Epoch, Event, Session, Stage};
/// let mut session = Session::new();
/// let epoch = Epoch {
///     connection: 1,
///     operation: 2,
///     maintenance: 0,
/// };
/// assert_eq!(
///     session.start(epoch, 0),
///     Ok(Stage::Connecting),
///     "begin connection"
/// );
/// assert_eq!(
///     session.event(epoch, 1, Event::Cancel),
///     Ok(Stage::Closing),
///     "cancel requires teardown"
/// );
/// assert_eq!(
///     session.cleanup(),
///     CleanupOutcome::Pending,
///     "waiting for idle"
/// );
/// ```
pub struct Session {
    /// Last attempt identity, retained after finish to reject reuse.
    epoch: Option<Epoch>,
    /// Current lifecycle stage.
    stage: Stage,
    /// First fault, independent of later cleanup observations.
    fault: Option<Fault>,
    /// Latest confirmed cleanup observation or deadline outcome.
    cleanup: CleanupOutcome,
    /// Last accepted monotonic timestamp in milliseconds.
    last_ms: u64,
    /// Absolute whole-stage deadline in milliseconds, never extended by bytes.
    deadline_ms: u64,
    /// True after the sole request permit was issued.
    request_taken: bool,
    /// Explicit collector policy; only valid INFO may open its longer closing window.
    collection_window: bool,
    /// Single raw receive allocation, also backing borrowed identity fields.
    decoder: FrameDecoder,
}

impl Default for Session {
    /// Returns an idle session with no attempt, request, clock or received evidence.
    ///
    /// The default session starts idle and issues one INFO permit after channel setup.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl Session {
    /// Returns an idle session without starting discovery, I/O or an operation clock.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Session, Stage};
    /// let session = Session::new();
    /// assert_eq!(session.stage(), Stage::Idle, "no connection yet");
    /// assert_eq!(session.deadline_ms(), None, "no deadline while idle");
    /// ```
    #[must_use = "retain session state through link cleanup"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            epoch: None,
            stage: Stage::Idle,
            fault: None,
            cleanup: CleanupOutcome::Pending,
            last_ms: 0,
            deadline_ms: 0,
            request_taken: false,
            collection_window: false,
            decoder: FrameDecoder::new(),
        }
    }

    /// Returns an idle INFO session reserving at most 90 seconds after valid INFO for a
    /// separately authorized collection and actual cleanup. Failures before valid INFO retain
    /// the five-second cleanup budget. No extra request is granted by this constructor.
    /// The owner must call [`Self::begin_link_cleanup`] when collection work stops.
    ///
    /// # Examples
    ///
    /// Cancellation before INFO gets only the normal five-second cleanup budget.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Session, Stage};
    /// let mut session = Session::new_for_collection();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(
    ///     session.deadline_ms(),
    ///     Some(5001),
    ///     "five seconds from cancellation"
    /// );
    /// ```
    #[must_use = "retain the extended operation deadline through cleanup"]
    #[inline]
    pub const fn new_for_collection() -> Self {
        Self {
            collection_window: true,
            ..Self::new()
        }
    }

    /// Starts actual link cleanup for `epoch` at monotonic `now_ms` milliseconds.
    /// Only Closing accepts this call; stale identities leave state unchanged. The deadline
    /// becomes the earlier of its existing bound and five seconds from now, never extending
    /// on repeated calls. Expired/reversed clocks retain a fault; no cleanup is acknowledged.
    /// Returns unit after bounding the deadline, or a stale, inactive or clock rejection.
    ///
    /// # Errors
    ///
    /// Rejects stale or inactive operations and latches reversed or expired clocks.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Rejected, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.begin_link_cleanup(epoch, 0),
    ///     Err(Rejected::NotActive),
    ///     "cannot close during setup"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(
    ///     session.begin_link_cleanup(epoch, 2),
    ///     Ok(()),
    ///     "start physical teardown"
    /// );
    /// assert_eq!(
    ///     session.deadline_ms(),
    ///     Some(5001),
    ///     "five seconds from cancellation"
    /// );
    /// ```
    #[inline]
    pub fn begin_link_cleanup(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<(), Rejected> {
        self.check_epoch(epoch)?;
        if self.stage != Stage::Closing {
            return Err(Rejected::NotActive);
        }
        self.check_time(now_ms)?;
        self.deadline_ms = self.deadline_ms.min(now_ms.saturating_add(CLEANUP_MS));
        Ok(())
    }

    /// Returns the fixed post-INFO allowance for this explicit constructor policy.
    ///
    /// A normal INFO completion leaves five seconds for cleanup.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    const fn closing_budget_ms(&self) -> u64 {
        if self.collection_window {
            COLLECTION_CLOSING_MS
        } else {
            CLEANUP_MS
        }
    }

    /// Starts a selected-peer attempt with `epoch` and monotonic `now_ms` milliseconds.
    /// Returns Connecting on admission or an explicit rejection/fault.
    /// Requires nonzero increasing connection/operation counters and nondecreasing
    /// maintenance generation. Restart also requires prior confirmed normal cleanup.
    /// Rejected admission leaves evidence unchanged; admitted clock overflow faults
    /// the new attempt. The owner must preserve counter uniqueness across Session instances.
    ///
    /// # Errors
    ///
    /// Rejects reuse, regressed generations, missing cleanup and invalid clocks. Deadline overflow faults the admitted
    /// epoch.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Rejected, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.start(epoch, 1),
    ///     Err(Rejected::CleanupUnconfirmed),
    ///     "still awaiting cleanup"
    /// );
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<Stage, Rejected> {
        if self.stage != Stage::Idle && (self.stage != Stage::Finished || self.cleanup != CleanupOutcome::Clean) {
            return Err(Rejected::CleanupUnconfirmed);
        }
        if let Some(previous) = self.epoch {
            if previous.connection == u64::MAX || previous.operation == u64::MAX {
                return Err(Rejected::EpochExhausted);
            }
            if epoch.connection <= previous.connection
                || epoch.operation <= previous.operation
                || epoch.maintenance < previous.maintenance
            {
                return Err(Rejected::InvalidEpoch);
            }
            if now_ms < self.last_ms {
                return Err(Rejected::InvalidEpoch);
            }
        }
        if epoch.connection == 0 || epoch.operation == 0 {
            return Err(Rejected::InvalidEpoch);
        }
        self.epoch = Some(epoch);
        self.stage = Stage::Connecting;
        self.fault = None;
        self.cleanup = CleanupOutcome::Pending;
        self.last_ms = now_ms;
        self.request_taken = false;
        self.decoder = FrameDecoder::new();
        self.set_deadline(now_ms, CONNECT_MS)?;
        Ok(self.stage)
    }

    /// Applies one owner `event` for `epoch` at monotonic `now_ms` milliseconds.
    /// Returns the resulting stage or a rejection; recorded faults remain inspectable.
    /// Stale events never change state or evidence. Deadline equality is expired.
    /// Each stage has its own fixed budget. Actual cleanup may arrive late and updates cleanup evidence,
    /// but cannot erase a timeout or turn any failed attempt into success.
    ///
    /// # Errors
    ///
    /// Rejects stale, inactive or out-of-sequence events and time violations. An actual cleanup receipt can still be
    /// recorded.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Rejected, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 7999, Event::Tick),
    ///     Ok(Stage::Connecting),
    ///     "tick before expiry"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 8000, Event::Tick),
    ///     Err(Rejected::Faulted),
    ///     "connection expiry"
    /// );
    /// ```
    #[inline]
    pub fn event(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        event: Event,
    ) -> Result<Stage, Rejected> {
        self.check_epoch(epoch)?;
        if let Event::CleanupComplete(result) = event {
            return self.confirm_cleanup(now_ms, result);
        }
        self.check_time(now_ms)?;
        match event {
            Event::Tick => return Ok(self.stage),
            Event::Cancel => {
                self.fail(Reason::Cancelled, now_ms);
                return Ok(self.stage);
            }
            Event::Park => {
                self.fail(Reason::Parked, now_ms);
                return Ok(self.stage);
            }
            Event::TransportFailed(error) => {
                self.fail(Reason::Transport(error), now_ms);
                return Ok(self.stage);
            }
            Event::Eof => {
                if self.stage == Stage::Closing && self.decoder.has_identity() && self.fault.is_none() {
                    return Ok(self.stage);
                }
                let reason = match self.decoder.finish() {
                    Err(error) => Reason::Protocol(error),
                    Ok(_) => Reason::Eof,
                };
                self.fail(reason, now_ms);
                return Err(Rejected::Faulted);
            }
            Event::Connected
            | Event::Discovered
            | Event::ParametersReady
            | Event::ChannelOpened
            | Event::InfoSent
            | Event::CleanupComplete(_) => {}
        }
        if self.fault.is_some() {
            return Err(Rejected::Faulted);
        }
        let (next, budget) = match (self.stage, event) {
            (Stage::Connecting, Event::Connected) => (Stage::Discovering, DISCOVERY_MS),
            (Stage::Discovering, Event::Discovered) => (Stage::TransportParameters, PARAMETERS_MS),
            (Stage::TransportParameters, Event::ParametersReady) => (Stage::OpeningCoc, OPEN_MS),
            (Stage::OpeningCoc, Event::ChannelOpened) => (Stage::SendingInfo, SEND_MS),
            (Stage::SendingInfo, Event::InfoSent) if self.request_taken => {
                if self.decoder.has_identity() {
                    (Stage::Closing, self.closing_budget_ms())
                } else {
                    (Stage::AwaitingInfo, REPLY_MS)
                }
            }
            _ => {
                self.fail(Reason::UnexpectedEvent, now_ms);
                return Err(Rejected::Faulted);
            }
        };
        self.stage = next;
        self.set_deadline(now_ms, budget)?;
        Ok(self.stage)
    }

    /// Issues the sole INFO permit for `epoch` at monotonic `now_ms` milliseconds.
    /// Returns the permit or a rejection without issuing a second request.
    /// Only `SendingInfo` may issue it. A second call never yields another request;
    /// transport send failure/cancellation must enter cleanup, never retry the bytes.
    ///
    /// # Errors
    ///
    /// Rejects stale, inactive, already-issued, expired or faulted attempts without granting a second request.
    ///
    /// # Examples
    ///
    /// Simulate owner events for a fresh channel. This example performs no I/O.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Rejected, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// for (event, stage) in [
    ///     (Event::Connected, Stage::Discovering),
    ///     (Event::Discovered, Stage::TransportParameters),
    ///     (Event::ParametersReady, Stage::OpeningCoc),
    ///     (Event::ChannelOpened, Stage::SendingInfo),
    /// ] {
    ///     assert_eq!(
    ///         session.event(epoch, 1, event),
    ///         Ok(stage),
    ///         "fresh setup event {event:?}"
    ///     );
    /// }
    /// assert_eq!(
    ///     session
    ///         .take_request(epoch, 1)
    ///         .map(|request| request.epoch()),
    ///     Ok(epoch),
    ///     "bind the request to this owner"
    /// );
    /// assert!(
    ///     matches!(
    ///         session.take_request(epoch, 2),
    ///         Err(Rejected::RequestAlreadyTaken)
    ///     ),
    ///     "no duplicate permit"
    /// );
    /// ```
    #[inline]
    pub fn take_request(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<InfoRequest, Rejected> {
        self.check_epoch(epoch)?;
        self.check_time(now_ms)?;
        if self.fault.is_some() {
            return Err(Rejected::Faulted);
        }
        if self.request_taken {
            return Err(Rejected::RequestAlreadyTaken);
        }
        if self.stage != Stage::SendingInfo {
            return Err(Rejected::NotActive);
        }
        self.request_taken = true;
        Ok(InfoRequest { epoch })
    }

    /// Feeds nonempty ordered `CoC` receive `bytes` for `epoch` at `now_ms` milliseconds.
    /// Returns framing progress or rejection, recording admitted input errors as the first fault.
    /// A reply racing successful send completion is retained, but cannot complete
    /// the operation before `InfoSent`. Valid INFO enters Closing; any later suffix
    /// supplied to this API before cleanup revokes success. This does not require
    /// a transport owner to keep receiving after Complete. Empty SDU, malformed input or unexpected
    /// phase faults immediately. Already-faulted or stale calls do not mutate the decoder.
    ///
    /// # Errors
    ///
    /// Rejects stale or inactive operations and faults current protocol, timing or stage errors.
    ///
    /// # Examples
    ///
    /// Simulate owner events for a fresh channel. This example performs no I/O.
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeStatus, Epoch, Event, Rejected, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// for (event, stage) in [
    ///     (Event::Connected, Stage::Discovering),
    ///     (Event::Discovered, Stage::TransportParameters),
    ///     (Event::ParametersReady, Stage::OpeningCoc),
    ///     (Event::ChannelOpened, Stage::SendingInfo),
    /// ] {
    ///     assert_eq!(
    ///         session.event(epoch, 1, event),
    ///         Ok(stage),
    ///         "fresh setup event {event:?}"
    ///     );
    /// }
    /// assert_eq!(
    ///     session
    ///         .take_request(epoch, 1)
    ///         .map(|request| request.epoch()),
    ///     Ok(epoch),
    ///     "bind the request to this owner"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 2, b"\x1f"),
    ///     Ok(DecodeStatus::NeedMore),
    ///     "partial INFO header"
    /// );
    /// assert_eq!(
    ///     session.receive(epoch, 3, &[]),
    ///     Err(Rejected::Faulted),
    ///     "empty SDU is invalid"
    /// );
    /// ```
    #[inline]
    pub fn receive(
        &mut self,
        epoch: Epoch,
        now_ms: u64,
        bytes: &[u8],
    ) -> Result<DecodeStatus, Rejected> {
        self.check_epoch(epoch)?;
        self.check_time(now_ms)?;
        if self.fault.is_some() {
            return Err(Rejected::Faulted);
        }
        if !self.request_taken || !matches!(self.stage, Stage::SendingInfo | Stage::AwaitingInfo | Stage::Closing) {
            self.fail(Reason::UnexpectedEvent, now_ms);
            return Err(Rejected::Faulted);
        }
        if bytes.is_empty() {
            self.fail(Reason::UnexpectedEmptySdu, now_ms);
            return Err(Rejected::Faulted);
        }
        match self.decoder.push(bytes) {
            Ok(status) => {
                if status == DecodeStatus::Complete && self.stage == Stage::AwaitingInfo {
                    self.stage = Stage::Closing;
                    self.set_deadline(now_ms, self.closing_budget_ms())?;
                }
                Ok(status)
            }
            Err(error) => {
                self.fail(Reason::Protocol(error), now_ms);
                Err(Rejected::Faulted)
            }
        }
    }

    /// Returns the current lifecycle stage; Closing is never application success.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(session.stage(), Stage::Closing, "cancel requires cleanup");
    /// ```
    #[must_use = "match the next event to the active stage"]
    #[inline]
    pub const fn stage(&self) -> Stage { self.stage }

    /// Returns the current/last epoch, or None before the first admitted start.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(session.epoch(), None, "no owner before start");
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(session.epoch(), Some(epoch), "admitted owner");
    /// ```
    #[must_use = "retain this permit identity"]
    #[inline]
    pub const fn epoch(&self) -> Option<Epoch> { self.epoch }

    /// Returns the first fault with its original stage and observed time, if any.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Event, Reason, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(session.fault(), None, "no failure yet");
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(
    ///     session.fault().map(|fault| fault.reason),
    ///     Some(Reason::Cancelled),
    ///     "operator cancellation"
    /// );
    /// ```
    #[must_use = "retain the first fault independently of cleanup"]
    #[inline]
    pub const fn fault(&self) -> Option<Fault> { self.fault }

    /// Returns cleanup observation separately from the operation's first fault.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{
    ///     CleanupOutcome,
    ///     CleanupResult,
    ///     Epoch,
    ///     Event,
    ///     Session,
    ///     Stage,
    /// };
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 2, Event::CleanupComplete(CleanupResult::Failed)),
    ///     Ok(Stage::Finished),
    ///     "record abnormal termination"
    /// );
    /// assert_eq!(
    ///     session.cleanup(),
    ///     CleanupOutcome::Failed,
    ///     "abnormal cleanup"
    /// );
    /// ```
    #[must_use = "verify actual cleanup before restart"]
    #[inline]
    pub const fn cleanup(&self) -> CleanupOutcome { self.cleanup }

    /// Returns absolute deadline milliseconds only while an attempt owns work/cleanup.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(session.deadline_ms(), None, "no deadline while idle");
    /// assert_eq!(
    ///     session.start(epoch, 25),
    ///     Ok(Stage::Connecting),
    ///     "start at 25 ms"
    /// );
    /// assert_eq!(
    ///     session.deadline_ms(),
    ///     Some(8025),
    ///     "absolute connection deadline"
    /// );
    /// ```
    #[must_use = "arm the stage deadline without extending it"]
    #[inline]
    pub const fn deadline_ms(&self) -> Option<u64> {
        match self.stage {
            Stage::Idle | Stage::Finished => None,
            Stage::Connecting
            | Stage::Discovering
            | Stage::TransportParameters
            | Stage::OpeningCoc
            | Stage::SendingInfo
            | Stage::AwaitingInfo
            | Stage::Closing => Some(self.deadline_ms),
        }
    }

    /// Returns borrowed received evidence and any structurally valid identity, even after a
    /// separate transport fault. A decoded identity alone is not a successful session.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{Epoch, Session, Stage};
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert!(session.decoder().raw().is_empty(), "no bytes before INFO");
    /// assert_eq!(
    ///     session.decoder().identity(),
    ///     None,
    ///     "no identity before reply"
    /// );
    /// ```
    #[must_use = "inspect received evidence without granting another request"]
    #[inline]
    pub const fn decoder(&self) -> &FrameDecoder { &self.decoder }

    /// Returns a terminal result only after Finished; success requires both a valid
    /// INFO and confirmed normal cleanup with no previous fault.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{
    ///     CleanupResult,
    ///     Epoch,
    ///     Event,
    ///     Fault,
    ///     Outcome,
    ///     Reason,
    ///     Session,
    ///     Stage,
    /// };
    /// let mut session = Session::new();
    /// let epoch = Epoch {
    ///     connection: 1,
    ///     operation: 2,
    ///     maintenance: 0,
    /// };
    /// assert_eq!(
    ///     session.start(epoch, 0),
    ///     Ok(Stage::Connecting),
    ///     "begin connection"
    /// );
    /// assert_eq!(
    ///     session.event(epoch, 1, Event::Cancel),
    ///     Ok(Stage::Closing),
    ///     "cancel requires teardown"
    /// );
    /// assert_eq!(session.outcome(), None, "cleanup still pending");
    /// assert_eq!(
    ///     session.event(epoch, 2, Event::CleanupComplete(CleanupResult::Clean)),
    ///     Ok(Stage::Finished),
    ///     "confirm normal idle"
    /// );
    /// assert!(
    ///     matches!(
    ///         session.outcome(),
    ///         Some(Outcome::Failed(Fault {
    ///             reason: Reason::Cancelled,
    ///             stage: Stage::Connecting,
    ///             at_ms: 1,
    ///         }))
    ///     ),
    ///     "clean teardown cannot undo cancellation"
    /// );
    /// ```
    #[must_use = "wait for confirmed cleanup before reporting success"]
    #[inline]
    pub fn outcome(&self) -> Option<Outcome> {
        if self.stage != Stage::Finished {
            return None;
        }
        if let Some(fault) = self.fault {
            return Some(Outcome::Failed(fault));
        }
        (self.cleanup == CleanupOutcome::Clean && self.decoder.has_identity()).then_some(Outcome::Success)
    }

    /// Checks exact `epoch` identity without changing any clock, buffer or fault.
    /// Returns unit on a match or `StaleEpoch` otherwise.
    ///
    /// # Errors
    ///
    /// A mismatched or absent active epoch returns `StaleEpoch`.
    ///
    /// An old generation cannot cancel the pending attempt.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    fn check_epoch(
        &self,
        epoch: Epoch,
    ) -> Result<(), Rejected> {
        if self.epoch == Some(epoch) {
            Ok(())
        } else {
            Err(Rejected::StaleEpoch)
        }
    }

    /// Checks monotonic `now_ms` and the current immutable deadline, faulting expired work.
    /// Returns unit while current or a rejection after recording any time fault.
    /// A cleanup timeout finishes the attempt but does not claim cleanup succeeded.
    ///
    /// # Errors
    ///
    /// An inactive stage is rejected. Reversal and deadline expiry latch a fault.
    ///
    /// At the exact cleanup deadline a receipt is late even if it confirms idle.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    fn check_time(
        &mut self,
        now_ms: u64,
    ) -> Result<(), Rejected> {
        if matches!(self.stage, Stage::Idle | Stage::Finished) {
            return Err(Rejected::NotActive);
        }
        if now_ms < self.last_ms {
            self.fail(Reason::TimeReversed, now_ms);
            return Err(Rejected::Faulted);
        }
        self.last_ms = now_ms;
        if now_ms >= self.deadline_ms {
            if self.stage == Stage::Closing {
                self.fail(Reason::CleanupTimedOut, now_ms);
                self.cleanup = CleanupOutcome::TimedOut;
                self.stage = Stage::Finished;
            } else {
                self.fail(Reason::TimedOut, now_ms);
            }
            return Err(Rejected::Faulted);
        }
        Ok(())
    }

    /// Sets deadline to `now_ms` plus `budget_ms`, faulting rather than wrapping milliseconds.
    /// Returns unit on success or Faulted after overflow; overflow ends cleanup as unconfirmed.
    ///
    /// # Errors
    ///
    /// An unrepresentable deadline fails the operation without claiming clean closure.
    ///
    /// An attempt at the maximum clock value cannot schedule connection expiry.
    /// See [`overflow_cannot_arm_a_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    fn set_deadline(
        &mut self,
        now_ms: u64,
        budget_ms: u64,
    ) -> Result<(), Rejected> {
        if let Some(deadline) = now_ms.checked_add(budget_ms) {
            self.deadline_ms = deadline;
            Ok(())
        } else {
            self.fail(Reason::ClockOverflow, now_ms);
            self.stage = Stage::Finished;
            self.cleanup = CleanupOutcome::TimedOut;
            Err(Rejected::Faulted)
        }
    }

    /// Records `reason` once at observed `now_ms`, then requires cleanup with a fixed budget.
    /// Repeated faults never reset the cleanup timer. Overflow ends as unconfirmed cleanup.
    ///
    /// A reversed cleanup timestamp records a clock fault even when cleanup succeeds.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    fn fail(
        &mut self,
        reason: Reason,
        now_ms: u64,
    ) {
        if self.fault.is_none() {
            self.fault = Some(Fault {
                stage: self.stage,
                reason,
                at_ms: now_ms,
            });
        }
        if !matches!(self.stage, Stage::Closing | Stage::Finished) {
            self.stage = Stage::Closing;
            if let Some(deadline) = self.last_ms.max(now_ms).checked_add(CLEANUP_MS) {
                self.deadline_ms = deadline;
            } else {
                self.stage = Stage::Finished;
                self.cleanup = CleanupOutcome::TimedOut;
            }
        }
    }

    /// Applies actual owner `result` at `now_ms`, retaining time/failure evidence.
    /// Returns Finished when the observation is admitted, or `NotActive` in unrelated stages.
    /// Late normal cleanup may unblock a fresh epoch but never erases the first fault.
    ///
    /// # Errors
    ///
    /// Rejects a receipt outside closing or a previously failed or timed-out cleanup. Clock faults remain recorded.
    ///
    /// A late clean receipt releases the link without converting a timeout to success.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    fn confirm_cleanup(
        &mut self,
        now_ms: u64,
        result: CleanupResult,
    ) -> Result<Stage, Rejected> {
        let late =
            self.stage == Stage::Finished && matches!(self.cleanup, CleanupOutcome::TimedOut | CleanupOutcome::Failed);
        if self.stage != Stage::Closing && !late {
            return Err(Rejected::NotActive);
        }
        if late {
            if now_ms < self.last_ms {
                self.fail(Reason::TimeReversed, now_ms);
            } else {
                self.last_ms = now_ms;
            }
        } else {
            let time = self.check_time(now_ms);
            // A real cleanup receipt still releases ownership after a clock
            // failure. It must not clear the fault already latched by check_time.
            match time {
                Err(Rejected::Faulted) if self.fault.is_some() => {}
                clock_result => clock_result?,
            }
        }
        self.cleanup = match result {
            CleanupResult::Clean => CleanupOutcome::Clean,
            CleanupResult::Failed => {
                self.fail(Reason::CleanupFailed, now_ms);
                CleanupOutcome::Failed
            }
        };
        self.stage = Stage::Finished;
        Ok(self.stage)
    }
}

impl fmt::Debug for Session {
    /// Report session progress without exposing transport data or device identities.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A completed INFO reply exposes status without including its serial number.
    /// See [`cleanup_receipt_retains_clock_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero/session.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Session")
            .field("stage", &self.stage)
            .field("last_ms", &self.last_ms)
            .field("request_taken", &self.request_taken)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Offline identity lifecycle checks for deadlines and owner observations.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use super::{CleanupOutcome, CleanupResult, Epoch, Event, Fault, Outcome, Reason, Rejected, Session, Stage};
    use crate::ble::canyonero::DecodeStatus;

    /// Fresh connection and operation, with no maintenance yet.
    const EPOCH: Epoch = Epoch {
        connection: 1,
        operation: 1,
        maintenance: 0,
    };

    /// Exercises a valid reply followed by a backwards or late cleanup observation.
    ///
    /// # Panics
    ///
    /// Panics if setup, privacy, ownership, deadlines or first-fault retention change.
    #[test]
    fn cleanup_receipt_retains_clock_fault() {
        for (now_ms, reason) in [(1, Reason::TimeReversed), (5002, Reason::CleanupTimedOut)] {
            let mut session = Session::default();
            assert_eq!(session.start(EPOCH, 0), Ok(Stage::Connecting));
            assert_eq!(
                session.event(Epoch { operation: 0, ..EPOCH }, 9, Event::Cancel),
                Err(Rejected::StaleEpoch)
            );
            for (event, stage) in [
                (Event::Connected, Stage::Discovering),
                (Event::Discovered, Stage::TransportParameters),
                (Event::ParametersReady, Stage::OpeningCoc),
                (Event::ChannelOpened, Stage::SendingInfo),
            ] {
                assert_eq!(session.event(EPOCH, 1, event), Ok(stage));
            }
            assert_eq!(
                session.take_request(EPOCH, 1).map(|permit| permit.bytes()),
                Ok(&[0x1F, 0x11, 0, 0])
            );
            assert!(matches!(
                session.take_request(EPOCH, 1),
                Err(Rejected::RequestAlreadyTaken)
            ));
            assert_eq!(session.event(EPOCH, 1, Event::InfoSent), Ok(Stage::AwaitingInfo));
            assert_eq!(
                session.receive(EPOCH, 2, b"\x1f\x91\0\x0a\n\n\nhidden\n"),
                Ok(DecodeStatus::Complete)
            );
            assert_eq!(session.deadline_ms(), Some(5002));
            let summary = format!("{session:?}");
            assert!(summary.contains("Closing"));
            assert!(!summary.contains("hidden"));
            assert_eq!(
                session.event(EPOCH, now_ms, Event::CleanupComplete(CleanupResult::Clean)),
                Ok(Stage::Finished)
            );
            assert_eq!(session.cleanup(), CleanupOutcome::Clean);
            assert_eq!(
                session.outcome(),
                Some(Outcome::Failed(Fault {
                    stage: Stage::Closing,
                    reason,
                    at_ms: now_ms
                }))
            );
        }
    }

    /// Verifies an unrepresentable first deadline never grants a send permit.
    ///
    /// # Panics
    ///
    /// Panics if clock overflow wraps or leaves a live request.
    #[test]
    fn overflow_cannot_arm_a_request() {
        let mut session = Session::new();
        assert_eq!(session.start(EPOCH, u64::MAX), Err(Rejected::Faulted));
        assert_eq!(session.fault().map(|fault| fault.reason), Some(Reason::ClockOverflow));
        assert!(matches!(
            session.take_request(EPOCH, u64::MAX),
            Err(Rejected::NotActive)
        ));
    }
}
