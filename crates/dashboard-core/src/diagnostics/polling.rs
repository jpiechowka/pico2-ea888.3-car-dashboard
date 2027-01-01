//! Capability-scoped polling, source admission and coherent acquisition publication.
//!
//! One owner for capability discovery, fair bounded polling and sample history.
//! The caller supplies known-DLC frames from a qualified transport epoch.
use core::fmt;
use core::ops::ControlFlow::{Break, Continue};

use dashboard_config::{SourceResolution, ValidatedConfig, resolve_source};

use super::CanFrame;
use super::client::{Client, Event, Failure, Response, TransactionError, TxAction, TxToken};
use super::obd::{self, Capabilities, Decoded, Support};
use super::request::Request;
use crate::acquisition::{AcquisitionModel, DashboardSnapshot, PublicationIdentity};
use crate::metrics::{Distribution, Histogram};
use crate::samples::{Quality, Sample, SensorId, Source};
use crate::warning_state::{CommandResult, WarningCommand};

/// Minimum milliseconds before the next request after successful completion.
pub const QUERY_GAP_MS: u64 = 20;
/// Whole-session quiet interval in milliseconds after any failed request.
pub const FAILURE_QUIET_MS: u64 = 1_000;
/// Fair scheduling order: three capability pages, coolant, intake, voltage and oil.
pub const PIDS: [u8; 7] = [0, 0x20, 0x40, 5, 0x0F, 0x42, 0x5C];
/// Unconfigured periods in milliseconds by PIDS index; zero means one-time discovery.
const PERIODS_MS: [u64; 7] = [0, 0, 0, 1_000, 1_000, 500, 1_500];
/// Reviewed Mode01 PID-to-canonical-channel mapping; no inferred manufacturer measurements.
const CHANNELS: [(u8, SensorId); 4] = [
    (5, SensorId::Water),
    (0x0F, SensorId::Iat),
    (0x42, SensorId::Battery),
    (0x5C, SensorId::Oil),
];

/// Transport/client admission failure requiring owner-level handling.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::client::TransactionError;
/// use dashboard_core::diagnostics::session::{Session, SessionError};
/// assert!(
///     matches!(
///         Session::new(0x7E8, 0),
///         Err(SessionError::Client(TransactionError::Epoch))
///     ),
///     "generation zero is reserved"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// Client error, including invalid address, stale completion or invalidated transport.
    Client(
        /// Original client classification.
        TransactionError,
    ),
}
/// Saturating lifetime counts; valid response timings include positive and negative replies only.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::session::Counters;
/// let counts = Counters::default();
/// assert_eq!(
///     (counts.replies, counts.last_reply_ms),
///     (0, None),
///     "missing timing has no numeric value"
/// );
/// ```
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Counters {
    /// Requests admitted and assigned a UART ticket.
    pub requested: u32,
    /// Original request tickets accepted after UART completion; excludes FC.
    pub transmitted: u32,
    /// Active timing records discarded on transport fault or epoch replacement.
    pub abandoned: u32,
    /// Positive replies admitted by quantity/capability validation.
    pub completed: u32,
    /// Matching terminal ECU negative replies.
    pub negative: u32,
    /// TX, response, total or inter-frame timeouts.
    pub timeouts: u32,
    /// Malformed transport/application data, pending-limit or oversize failures.
    pub malformed: u32,
    /// Transport-fault occurrences; per-channel counts require an active request.
    pub transport_faults: u32,
    /// Positive/negative outcomes with a valid original-request UART completion timestamp.
    pub replies: u32,
    /// Latest measured UART-completion-to-reply milliseconds; None before a timed outcome.
    pub last_reply_ms: Option<u64>,
    /// Minimum measured reply milliseconds over retained lifetime evidence.
    pub min_reply_ms: Option<u64>,
    /// Maximum measured reply milliseconds over retained lifetime evidence.
    pub max_reply_ms: Option<u64>,
}
/// Terminal request classification used consistently by aggregate and per-PID metrics.
#[derive(Clone, Copy)]
enum Outcome {
    /// Positive response passed quantity/capability admission.
    Positive,
    /// Matching terminal negative response.
    Negative,
    /// A bounded transport/request deadline expired.
    Timeout,
    /// Non-timeout response or decode/admission failure.
    Malformed,
}
impl Counters {
    /// Saturating-increments `outcome`; optional `reply_ms` records valid elapsed
    /// milliseconds and updates last/min/max. None leaves timing evidence unchanged.
    ///
    /// A response at 4 ms to a request sent at 1 ms contributes 3 ms. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn finish(
        &mut self,
        outcome: Outcome,
        reply_ms: Option<u64>,
    ) {
        let count = match outcome {
            Outcome::Positive => &mut self.completed,
            Outcome::Negative => &mut self.negative,
            Outcome::Timeout => &mut self.timeouts,
            Outcome::Malformed => &mut self.malformed,
        };
        *count = count.saturating_add(1);
        if let Some(ms) = reply_ms {
            self.replies = self.replies.saturating_add(1);
            self.last_reply_ms = Some(ms);
            self.min_reply_ms = Some(self.min_reply_ms.map_or(ms, |old| old.min(ms)));
            self.max_reply_ms = Some(self.max_reply_ms.map_or(ms, |old| old.max(ms)));
        }
    }
}
/// Correlates one scheduled PID with original UART completion, excluding FC timings.
struct ActiveTiming {
    /// Index into PIDS and parallel per-channel arrays.
    index: usize,
    /// Original request's exact completion token.
    request_tx: TxToken,
    /// Accepted original UART completion milliseconds, absent until sent.
    sent_ms: Option<u64>,
}
/// Lifetime request metrics for one scheduled PID, including capability pages.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::session::{ChannelTelemetry, Session};
/// let first = Session::new(0x7E8, 1).map(|link| {
///     let [discovery, ..]: [ChannelTelemetry; 7] = link.telemetry().channels;
///     (discovery.pid, discovery.counters.requested)
/// });
/// assert_eq!(first, Ok((0, 0)), "discovery row before polling");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelTelemetry {
    /// Mode01 PID from PIDS.
    pub pid: u8,
    /// Saturating request/outcome and exact min/max/last timing counters.
    pub counters: Counters,
    /// Bounded histogram summary of positive/negative reply milliseconds.
    pub reply_ms: Distribution,
}
/// Coherent copy of session identity and all seven PID metrics.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::session::{Session, Telemetry};
/// let observed = Session::new(0x7E9, 4).and_then(|mut link| {
///     link.tick(10)?;
///     let report: Telemetry = link.telemetry();
///     Ok((report.ecu, report.epoch, report.at_ms))
/// });
/// assert_eq!(
///     observed,
///     Ok((0x7E9, 4, 10)),
///     "one clock and identity per report"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Telemetry {
    /// Fixed eleven-bit OBD responder identifier.
    pub ecu: u16,
    /// Current qualified transport generation; counters may include older epochs.
    pub epoch: u64,
    /// Last admitted session time in monotonic milliseconds.
    pub at_ms: u64,
    /// PIDS-order metrics, including discovery requests.
    pub channels: [ChannelTelemetry; 7],
}
/// Scheduling state reset at every newly qualified transport epoch.
#[derive(Clone, Copy, Default)]
struct Slot {
    /// Earliest next admission time in monotonic milliseconds.
    due: u64,
    /// Saturating consecutive failures; backoff exponent is separately capped at five.
    failures: u8,
    /// Capability page has been successfully recorded in this epoch.
    discovered: bool,
}

/// One responder's bounded poll scheduler, capability evidence and canonical acquisition model.
/// Only advertised reviewed PIDs are polled; this type performs no physical I/O.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::session::Session;
/// let action=Session::new(0x7E8,1).and_then(|mut link| link.poll(0));
/// assert!(matches!(action,Ok(Some(tx)) if tx.frame.data()==[2,1,0,0,0,0,0,0]),"discovery precedes measurements");
/// ```
pub struct Session<'config> {
    /// Sole active request and ISO-TP transaction state.
    client: Client,
    /// Current-epoch capability bitmaps, never inferred from timeout.
    capabilities: Capabilities,
    /// Shared last-good values, quality, histories and warning state bound to configuration.
    model: AcquisitionModel<&'config ValidatedConfig>,
    /// Due time/backoff/discovery state in PIDS order.
    slots: [Slot; 7],
    /// First index for the next bounded round-robin scan.
    cursor: usize,
    /// Earliest whole-session request time after completion/failure.
    next_query: u64,
    /// Last accepted protocol timestamp in monotonic milliseconds.
    last_ms: u64,
    /// Aggregate lifetime metrics, retained across epochs.
    counters: Counters,
    /// Per-PID lifetime counters in PIDS order.
    channels: [Counters; 7],
    /// Current request correlation; removed exactly once on outcome/abandonment.
    timing: Option<ActiveTiming>,
    /// Fixed-size lifetime reply histograms in milliseconds.
    reply_ms: [Histogram<160>; 7],
}

/// Validate only the small transport fields before assembling a large owner.
/// Kept inside diagnostics so callers cannot bypass Session validation.
pub(super) struct PreparedSession {
    /// Validated distinct eleven-bit request/response identifiers and nonzero epoch.
    client: Client,
    /// Empty pages bound to the same responder and epoch.
    capabilities: Capabilities,
}
/// Return empty capability evidence for responder `ecu` in 0x7E8..=0x7EF and owner `epoch`.
/// The client separately enforces a nonzero, strictly increasing generation.
///
/// A fresh 0x7E8 responder requires PID zero discovery first. See
/// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
///
/// # Errors
///
/// Return the same client address error at initial construction and recovery.
fn empty_capabilities(
    ecu: u16,
    epoch: u64,
) -> Result<Capabilities, SessionError> {
    Capabilities::new(ecu, epoch).map_err(|_invalid_responder| SessionError::Client(TransactionError::Address))
}

impl PreparedSession {
    /// Returns validated small construction state for `ecu` in 0x7E8..=0x7EF and
    /// nonzero `epoch`, or a mapped address/epoch error. Request address is ecu-8.
    ///
    /// Epoch 1 and response ID 0x7E8 allow a fresh capability query. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Reject an out-of-range responder or epoch zero before allocating session state.
    pub(super) fn new(
        ecu: u16,
        epoch: u64,
    ) -> Result<Self, SessionError> {
        let capabilities = empty_capabilities(ecu, epoch)?;
        let tx = ecu
            .checked_sub(8)
            .ok_or(SessionError::Client(TransactionError::Address))?;
        let client = Client::new(tx, ecu, epoch).map_err(SessionError::Client)?;
        Ok(Self { client, capabilities })
    }

    /// Consumes validated inputs and returns an initialized session bound to optional
    /// immutable `config`; None selects legacy generic polling periods.
    ///
    /// With no configuration the session discovers generic coolant support. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    pub(super) fn assemble(
        self,
        config: Option<&ValidatedConfig>,
    ) -> Session<'_> {
        if config.is_some() {
            self.assemble_variant::<true>(config)
        } else {
            self.assemble_variant::<false>(config)
        }
    }

    /// Returns the fully initialized owner for optional `config` after branch dispatch.
    ///
    /// # Panics
    /// A mismatched `CONFIGURED` flag violates the storage initialization invariant.
    ///
    /// Legacy construction starts with no transmitted queries. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    #[inline]
    fn assemble_variant<const CONFIGURED: bool>(
        self,
        config: Option<&ValidatedConfig>,
    ) -> Session<'_> {
        let mut session = self.construction_base::<CONFIGURED>(config);
        session.initialize_measurements();
        session
    }

    /// Returns the bound owner storage for optional `config`, before measurement
    /// initialization. Call `initialize_measurements` before publication.
    ///
    /// # Panics
    /// The `CONFIGURED` storage variant must agree with the presence of `config`.
    ///
    /// An empty responder history gains its first sample on the capability reply. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    #[inline]
    pub(super) fn construction_base<const CONFIGURED: bool>(
        self,
        config: Option<&ValidatedConfig>,
    ) -> Session<'_> {
        Session {
            client: self.client,
            capabilities: self.capabilities,
            model: AcquisitionModel::session_base::<CONFIGURED>(config),
            slots: [Slot::default(); 7],
            cursor: 0,
            next_query: 0,
            last_ms: 0,
            counters: Counters::default(),
            channels: [Counters::default(); 7],
            timing: None,
            reply_ms: const { [const { Histogram::new() }; 7] },
        }
    }
}
impl<'config> Session<'config> {
    /// Completes source/quality initialization for this bound responder; construction calls exactly once.
    ///
    /// A new session can publish transport errors before a first coolant value. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    pub(super) fn initialize_measurements(&mut self) { self.model.initialize_for_session(self.client.response_id()); }

    /// Returns an unconfigured session for `ecu` in 0x7E8..=0x7EF and nonzero `epoch`,
    /// or address/epoch error. Capability discovery precedes reviewed measurement requests.
    ///
    /// # Errors
    ///
    /// Reject an address outside 0x7E8..=0x7EF or a zero epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let first = Session::new(0x7EF, 1)
    ///     .and_then(|mut link| link.poll(0))
    ///     .map(|action| action.map(|tx| tx.frame.id()));
    /// assert_eq!(first, Ok(Some(0x7E7)), "highest permitted responder");
    /// assert!(
    ///     matches!(
    ///         Session::new(0x7F0, 1),
    ///         Err(SessionError::Client(TransactionError::Address))
    ///     ),
    ///     "out of range"
    /// );
    /// ```
    #[inline]
    pub fn new(
        ecu: u16,
        epoch: u64,
    ) -> Result<Self, SessionError> {
        Self::new_inner(ecu, epoch, None)
    }

    /// Returns a session bound for its lifetime to `config`, responder `ecu` and nonzero
    /// `epoch`; invalid responder/epoch returns an error. Only matching configured OBD
    /// sources are eligible; unsupported/unqualified sources remain unavailable.
    ///
    /// # Errors
    ///
    /// Reject a responder outside 0x7E8..=0x7EF or a zero epoch before binding the configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let checked = validate(default_config()).map(|config| {
    ///     let bound =
    ///         Session::configured(0x7E8, 1, &config).map(|link| link.configuration().is_some());
    ///     let invalid = Session::configured(0x7E8, 0, &config);
    ///     (bound, invalid.map(|link| link.telemetry().epoch))
    /// });
    /// assert_eq!(
    ///     checked,
    ///     Ok((Ok(true), Err(SessionError::Client(TransactionError::Epoch)))),
    ///     "valid binding and zero-epoch rejection"
    /// );
    /// ```
    #[inline]
    pub fn configured(
        ecu: u16,
        epoch: u64,
        config: &'config ValidatedConfig,
    ) -> Result<Self, SessionError> {
        Self::new_inner(ecu, epoch, Some(config))
    }

    /// Returns the immutable bound configuration, or None for legacy periods/source policy.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let legacy = Session::new(0x7E8, 1)
    ///     .map(|session| Session::configuration(&session).map(|cfg| cfg.config().orientation));
    /// assert_eq!(legacy, Ok(None), "no configured source overrides");
    /// ```
    #[must_use = "only the configured owner may resolve channel overrides"]
    #[inline]
    pub fn configuration(&self) -> Option<&ValidatedConfig> { self.model.configuration() }

    /// Returns initialized state for responder `ecu`, nonzero `epoch` and optional
    /// immutable `config`; invalid addressing/epoch returns `SessionError` before assembly.
    ///
    /// A fresh session starts without a measured latency. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Return the preparatory address or generation error without constructing the large model.
    fn new_inner(
        ecu: u16,
        epoch: u64,
        config: Option<&'config ValidatedConfig>,
    ) -> Result<Self, SessionError> {
        Ok(PreparedSession::new(ecu, epoch)?.assemble(config))
    }

    /// Returns a coherent copy of acquisition values, quality, statistics and warning state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// use dashboard_core::samples::SensorId;
    /// let water =
    ///     Session::new(0x7E8, 1).map(|link| Session::snapshot(&link).value_at(SensorId::Water, 0));
    /// assert_eq!(water, Ok(None), "no coolant measurement before discovery");
    /// ```
    #[must_use = "a copied snapshot carries the coherent publication state"]
    #[inline]
    pub fn snapshot(&self) -> DashboardSnapshot { self.model.snapshot() }

    /// Return the current acquisition proof without copying measurements, or `None`
    /// when the session must publish unconditionally. Link state is independent.
    ///
    /// An offline session receives a fresh proof after a statistics reset.
    /// See [`producer_proof_tracks_every_idle_demo_and_wired_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_acquisition.rs).
    pub(crate) fn publication_identity(&self) -> Option<PublicationIdentity> { self.model.publication_identity() }

    /// Presentation advances even when transport is offline or parked.
    /// `now` is monotonic milliseconds passed to shared expiry/history/warning logic;
    /// no request is scheduled and no synthetic measurement is inserted.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let elapsed = Session::new(0x7E8, 1).map(|mut link| {
    ///     Session::tick_measurements(&mut link, 500);
    ///     (link.counters().requested, link.telemetry().at_ms)
    /// });
    /// assert_eq!(
    ///     elapsed,
    ///     Ok((0, 0)),
    ///     "measurement expiry cannot start work or advance the protocol clock"
    /// );
    /// ```
    #[inline]
    pub fn tick_measurements(
        &mut self,
        now: u64,
    ) {
        self.model.tick(now);
    }

    /// Returns aggregate lifetime counters, including previous transport epochs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let counts = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     let tx = link.poll(0)?;
    ///     let counters = Session::counters(&link);
    ///     Ok((tx.is_some(), counters.requested, counters.transmitted))
    /// });
    /// assert_eq!(
    ///     counts,
    ///     Ok((true, 1, 0)),
    ///     "admission is separate from UART completion"
    /// );
    /// ```
    #[must_use = "reading counters has no reset effect"]
    #[inline]
    pub const fn counters(&self) -> Counters { self.counters }

    /// Lifetime counters, including discovery pages, retained across epochs.
    /// Returns the counters for scheduled `pid`, or None for a PID outside PIDS.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let observed = Session::new(0x7E8, 1).map(|link| {
    ///     (
    ///         Session::channel(&link, 5).map(|row| row.replies),
    ///         Session::channel(&link, 0xFF),
    ///     )
    /// });
    /// assert_eq!(observed, Ok((Some(0), None)), "idle versus absent channel");
    /// ```
    #[must_use = "an unknown PID has no counters"]
    #[inline]
    pub fn channel(
        &self,
        pid: u8,
    ) -> Option<Counters> {
        let index = PIDS.iter().position(|&known| known == pid)?;
        self.channels.get(index).copied()
    }

    /// Call outside latency-sensitive receive work; percentile scans are bounded.
    /// Returns current identity/time and all seven lifetime histogram/counter summaries.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::{PIDS, Session};
    /// let report = Session::new(0x7ED, 2).map(|link| Session::telemetry(&link));
    /// assert_eq!(
    ///     report.map(|info| {
    ///         (
    ///             info.ecu,
    ///             info.epoch,
    ///             info.channels.map(|channel| channel.pid),
    ///         )
    ///     }),
    ///     Ok((0x7ED, 2, PIDS)),
    ///     "all seven rows retain polling order"
    /// );
    /// ```
    #[must_use = "the report copies the current session identity"]
    #[inline]
    pub fn telemetry(&self) -> Telemetry {
        Telemetry {
            ecu: self.client.response_id(),
            epoch: self.client.epoch(),
            at_ms: self.last_ms,
            channels: {
                let row = |pid, counters, histogram: &Histogram<160>| {
                    ChannelTelemetry {
                        pid,
                        counters,
                        reply_ms: histogram.summary(),
                    }
                };
                [
                    row(PIDS[0], self.channels[0], &self.reply_ms[0]),
                    row(PIDS[1], self.channels[1], &self.reply_ms[1]),
                    row(PIDS[2], self.channels[2], &self.reply_ms[2]),
                    row(PIDS[3], self.channels[3], &self.reply_ms[3]),
                    row(PIDS[4], self.channels[4], &self.reply_ms[4]),
                    row(PIDS[5], self.channels[5], &self.reply_ms[5]),
                    row(PIDS[6], self.channels[6], &self.reply_ms[6]),
                ]
            },
        }
    }

    /// Discards current timing once and increments abandoned counts; `fault` also
    /// increments that PID's transport-fault count. Aggregate fault counting is separate.
    ///
    /// Loss before coolant transmit completion abandons that request exactly once. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn abandon(
        &mut self,
        fault: bool,
    ) {
        if let Some(active) = self.timing.take() {
            let Some(channel) = self.channels.get_mut(active.index) else {
                // Refuse to reuse a transport if its timing ticket lost its owner.
                self.client.invalidate_transport();
                return;
            };
            channel.abandoned = channel.abandoned.saturating_add(1);
            channel.transport_faults = channel.transport_faults.saturating_add(u32::from(fault));
            self.counters.abandoned = self.counters.abandoned.saturating_add(1);
        }
    }

    /// Returns whether the client forbids requests until a newly qualified transport epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let fault = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     link.transport_fault(100)?;
    ///     Ok(Session::requires_new_epoch(&link))
    /// });
    /// assert_eq!(fault, Ok(true), "a wire fault prevents polling");
    /// ```
    #[must_use = "a wire fault blocks new requests until the transport is requalified"]
    #[inline]
    pub const fn requires_new_epoch(&self) -> bool { self.client.requires_new_epoch() }

    /// Applies producer-side `command` at monotonic `now` in milliseconds. Returns the
    /// shared warning engine's accepted/replayed/rejected result; does not schedule traffic.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// use dashboard_core::warning_state::{CommandResult, WarningCommand};
    /// let request = WarningCommand {
    ///     request_id: 4,
    ///     run_id: 1,
    ///     observed_event_serial: 1,
    ///     rules: 5,
    /// };
    /// let receipt = Session::new(0x7E8, 1)
    ///     .map(|mut link| Session::apply_warning_command(&mut link, request, 5));
    /// assert_eq!(
    ///     receipt,
    ///     Ok(CommandResult {
    ///         request_id: 4,
    ///         accepted: 0,
    ///         rejected: 5
    ///     }),
    ///     "legacy sessions lack configured warnings"
    /// );
    /// ```
    #[inline]
    pub fn apply_warning_command(
        &mut self,
        command: WarningCommand,
        now: u64,
    ) -> CommandResult {
        self.model.apply_warning_command(command, now)
    }

    /// Applies strictly newer nonzero reset `generation`. Returns whether statistics
    /// were reset; raw values/quality and transport/capability identity are preserved.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::session::Session;
    /// let ack = Session::new(0x7E8, 1).map(|mut link| {
    ///     (
    ///         Session::reset_statistics(&mut link, 7),
    ///         Session::reset_statistics(&mut link, 7),
    ///         link.snapshot().reset_generation(),
    ///     )
    /// });
    /// assert_eq!(ack, Ok((true, false, 7)), "duplicate reset has no effect");
    /// ```
    #[inline]
    pub fn reset_statistics(
        &mut self,
        generation: u64,
    ) -> bool {
        self.model.reset_statistics(generation)
    }

    /// Publishes `quality` for every sensor at monotonic `now` in milliseconds using
    /// shared status admission; last-good numbers remain distinct from unavailable quality.
    ///
    /// Loss during the second request makes coolant quality unavailable. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn fault_all(
        &mut self,
        quality: Quality,
        now: u64,
    ) {
        for id in SensorId::ALL {
            self.publish_fault(id, quality, now);
        }
    }

    /// Attempt one fault transition for `id` to `quality` at boot-relative `now` milliseconds.
    /// Valid, stale, duplicate or earlier statuses leave the current sample intact. Never
    /// retry it with a fabricated timestamp to force a transition.
    ///
    /// # Panics
    ///
    /// A changed sample requires an available acquisition sequence number.
    /// Exhaustion panics before replacing the previous quality.
    ///
    /// A lost session records transport failure without a fabricated water temperature. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn publish_fault(
        &mut self,
        id: SensorId,
        quality: Quality,
        now: u64,
    ) {
        let before = self.model.sample_sequence();
        let changed = self.model.mark_fault(id, quality, now);
        debug_assert_eq!(
            before.checked_add(u64::from(changed)),
            Some(self.model.sample_sequence()),
            "only a new fault publishes a new measurement sequence"
        );
    }

    /// Admits monotonic `now` in milliseconds. Returns success and advances protocol time;
    /// reversal abandons active timing, invalidates transport and publishes `TransportError`
    /// at the last accepted time before returning Clock.
    ///
    /// A monotonic transition from 100 to 101 ms can expire an unwritten request. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Clock reversal abandons pending timing and faults the transport at the last accepted time.
    fn clock(
        &mut self,
        now: u64,
    ) -> Result<(), SessionError> {
        if now < self.last_ms {
            self.abandon(true);
            self.client.invalidate_transport();
            self.fault_all(Quality::TransportError, self.last_ms);
            return Err(SessionError::Client(TransactionError::Clock));
        }
        self.last_ms = now;
        Ok(())
    }

    /// Returns successful client `result` unchanged or maps its error. Clock/Exhausted/
    /// `WireFault` additionally abandon work and invalidate all quality at max(last time,
    /// `now`), in milliseconds; stale tokens and ordinary admission errors do not.
    ///
    /// A matching reply from epoch 1 reaches the session at 4 ms. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Preserve the client error and invalidate active measurements on terminal failures.
    fn client_result<T>(
        &mut self,
        result: Result<T, TransactionError>,
        now: u64,
    ) -> Result<T, SessionError> {
        result.map_err(|error| {
            if matches!(
                error,
                TransactionError::Clock | TransactionError::Exhausted | TransactionError::WireFault
            ) {
                self.last_ms = self.last_ms.max(now);
                self.abandon(true);
                self.client.invalidate_transport();
                self.fault_all(Quality::TransportError, self.last_ms);
            }
            SessionError::Client(error)
        })
    }

    /// Invalidates active work and all sample quality at monotonic `now` in milliseconds,
    /// incrementing the aggregate transport count. Returns success or a clock error;
    /// recovery requires `change_epoch` after an externally qualified new boundary.
    ///
    /// # Errors
    ///
    /// Reject clock reversal and fault the session at its last accepted time.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let stopped = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     Session::transport_fault(&mut link, 20)?;
    ///     Ok((
    ///         link.counters().transport_faults,
    ///         link.poll(21),
    ///         Session::transport_fault(&mut link, 19),
    ///     ))
    /// });
    /// assert_eq!(
    ///     stopped,
    ///     Ok((
    ///         1,
    ///         Err(SessionError::Client(TransactionError::WireFault)),
    ///         Err(SessionError::Client(TransactionError::Clock))
    ///     )),
    ///     "a fault requires recovery"
    /// );
    /// ```
    // Keep infrequent fault teardown out of the resident acquisition poll frame.
    #[inline(never)]
    pub fn transport_fault(
        &mut self,
        now: u64,
    ) -> Result<(), SessionError> {
        self.clock(now)?;
        self.abandon(true);
        self.client.invalidate_transport();
        self.fault_all(Quality::TransportError, now);
        self.counters.transport_faults = self.counters.transport_faults.saturating_add(1);
        Ok(())
    }

    /// Call only after the adapter owner establishes a new qualified boundary.
    /// Last-good history and request generations survive; old capabilities do not.
    /// `epoch` must strictly increase and `now` is monotonic milliseconds. Returns
    /// success after clearing schedules/capabilities and marking quality Unknown;
    /// stale epoch rejects before any clock/state effect, reversal invalidates transport.
    ///
    /// # Errors
    ///
    /// Reject stale epochs before clock checks. An invalid responder fails before replacement. Regressed time
    /// invalidates the wire.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let result = Session::new(0x7E8, 3).and_then(|mut link| {
    ///     let stale = Session::change_epoch(&mut link, 3, u64::MAX);
    ///     Session::change_epoch(&mut link, 4, 5)?;
    ///     let info = link.telemetry();
    ///     Ok((stale, info.epoch, info.at_ms))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((Err(SessionError::Client(TransactionError::Epoch)), 4, 5)),
    ///     "a rejected epoch cannot advance time"
    /// );
    /// ```
    // Do not retain the replacement-page temporary in the normal polling loop.
    #[inline(never)]
    pub fn change_epoch(
        &mut self,
        epoch: u64,
        now: u64,
    ) -> Result<(), SessionError> {
        // Reject an old boundary without advancing the current time or state.
        if epoch <= self.client.epoch() {
            return Err(SessionError::Client(TransactionError::Epoch));
        }
        // Construct the replacement before changing either owner. A failed
        // validation must never pair a new client epoch with the old PID bits.
        let capabilities = empty_capabilities(self.client.response_id(), epoch)?;
        self.clock(now)?;
        self.client.change_epoch(epoch, now).map_err(SessionError::Client)?;
        self.abandon(false);
        self.capabilities = capabilities;
        self.slots = [Slot::default(); 7];
        self.cursor = 0;
        self.next_query = now;
        self.fault_all(Quality::Unknown, now);
        Ok(())
    }

    /// Returns whether PIDS `index` is configured and advertised (or a needed,
    /// undiscovered capability page). An index outside the seven slots is never eligible.
    ///
    /// The first bitmap admits PID 5 without a continuation request. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn eligible(
        &self,
        index: usize,
    ) -> bool {
        let Some(&pid) = PIDS.get(index) else { return false };
        if index < 3 {
            (3..PIDS.len()).any(|i| self.period(i).is_some())
                && self.slots.get(index).is_some_and(|slot| !slot.discovered)
                && (index == 0 || self.capabilities.supported(pid) == Support::Supported)
        } else {
            self.period(index).is_some() && self.capabilities.supported(pid) == Support::Supported
        }
    }

    /// Returns milliseconds for PIDS `index`: zero for discovery, legacy default
    /// without configuration, or the matching configured OBD period. None disables an
    /// incompatible source or an index outside the seven-slot contract.
    ///
    /// An unconfigured session uses the legacy coolant schedule. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn period(
        &self,
        index: usize,
    ) -> Option<u64> {
        if index < 3 {
            return Some(0);
        }
        let Some(config) = self.configuration() else {
            return PERIODS_MS.get(index).copied();
        };
        let &(_, channel) = CHANNELS.get(index.checked_sub(3)?)?;
        match resolve_source(
            config,
            channel.channel(),
            self.client.response_id().checked_sub(8)?,
            self.client.response_id(),
        ) {
            SourceResolution::Obd {
                pid,
                period_ms,
                freshness_ms: _,
            } => (PIDS.get(index) == Some(&pid)).then(|| u64::from(period_ms)),
            SourceResolution::Disabled
            | SourceResolution::Unavailable {
                definition: _,
                reason: _,
            } => None,
        }
    }

    /// Advance active transaction deadlines even when receive backlog prevents
    /// admitting a new request. This method never schedules a request.
    /// `now` is monotonic milliseconds. Returns protocol status after measurement
    /// expiry; terminal client faults invalidate quality and return an error.
    ///
    /// # Errors
    ///
    /// Return clock, wire or terminal client failures. An expired transaction with ambiguous transmission requires a
    /// new epoch.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let result = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     Session::tick(&mut link, 10)?;
    ///     Ok((link.counters().requested, Session::tick(&mut link, 9)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((0, Err(SessionError::Client(TransactionError::Clock)))),
    ///     "idle ticks admit no requests"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now: u64,
    ) -> Result<(), SessionError> {
        self.tick_measurements(now);
        self.tick_protocol(now)
    }

    /// Advances protocol deadlines at monotonic `now` in milliseconds without ticking
    /// measurements or scheduling a request. Returns an owner-handled error for clock/
    /// terminal wire failures; ordinary transaction failures update counters/backoff.
    ///
    /// An unconfirmed action at 101 ms invalidates wire ownership. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Reject clock reversal, terminal transport faults and any unowned follow-up transmission.
    pub(crate) fn tick_protocol(
        &mut self,
        now: u64,
    ) -> Result<(), SessionError> {
        self.clock(now)?;
        let result = self.client.tick(now);
        let event = self.client_result(result, now)?;
        // Deadlines may retire a transaction, but tick has no TX owner.
        // Reject a future client change that would otherwise drop an unsent permit.
        if self.event(event, now).is_some() {
            return self.client_result(Err(TransactionError::WireFault), now);
        }
        if self.client.requires_new_epoch() {
            return Err(SessionError::Client(TransactionError::WireFault));
        }
        Ok(())
    }

    /// Ticks measurements/protocol at monotonic `now` in milliseconds, then returns
    /// at most one due eligible request, None while busy/backing off, or an owner-handled
    /// error. A bounded seven-slot round-robin scan prevents unbounded catch-up.
    ///
    /// # Errors
    ///
    /// Return clock or client failures, including transport invalidation and counter exhaustion.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let result = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     let first = Session::poll(&mut link, 1)?;
    ///     let busy = Session::poll(&mut link, 2)?;
    ///     Ok((
    ///         first.map(|tx| tx.frame.id()),
    ///         busy,
    ///         Session::poll(&mut link, 0),
    ///     ))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((
    ///         Some(0x7E0),
    ///         None,
    ///         Err(SessionError::Client(TransactionError::Clock))
    ///     )),
    ///     "at most one outstanding request"
    /// );
    /// ```
    #[inline]
    pub fn poll(
        &mut self,
        now: u64,
    ) -> Result<Option<TxAction>, SessionError> {
        self.tick_measurements(now);
        self.poll_protocol(now)
    }

    /// Returns at most one due eligible request at monotonic `now` in milliseconds
    /// after protocol checks, without measurement expiry. None means no admission;
    /// clock/terminal errors invalidate transport. Vehicle calls only with drained RX.
    ///
    /// A capability query precedes the fresh coolant request. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    ///
    /// # Errors
    ///
    /// Reject terminal client errors, ambiguous wire ownership or a non-monotonic clock.
    pub(crate) fn poll_protocol(
        &mut self,
        now: u64,
    ) -> Result<Option<TxAction>, SessionError> {
        self.tick_protocol(now)?;
        if self.client.active() || now < self.next_query {
            return Ok(None);
        }
        for index in (self.cursor..PIDS.len()).chain(0..self.cursor) {
            if self.eligible(index) && self.slots.get(index).is_some_and(|slot| slot.due <= now) {
                let Some((&pid, counters)) = PIDS.get(index).zip(self.channels.get_mut(index)) else {
                    return self.client_result(Err(TransactionError::WireFault), now);
                };
                let tx = match self.client.start(Request::Obd(pid), now) {
                    Ok(action) => action,
                    Err(error) => return self.client_result(Err(error), now),
                };
                self.timing = Some(ActiveTiming {
                    index,
                    request_tx: tx.token,
                    sent_ms: None,
                });
                counters.requested = counters.requested.saturating_add(1);
                self.counters.requested = self.counters.requested.saturating_add(1);
                let next = index.strict_add(1);
                self.cursor = if next == PIDS.len() { 0 } else { next };
                return Ok(Some(tx));
            }
        }
        Ok(None)
    }

    /// Processes known-DLC `frame` from qualified `epoch` at monotonic `now` in
    /// milliseconds. Returns optional FC transmission or an owner-handled client error;
    /// valid positive outcomes update capabilities/samples, failures update quality/backoff.
    ///
    /// # Errors
    ///
    /// Return clock, client or follow-up admission failures. Unrelated frames leave the request pending unless its
    /// deadline expires.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::CanFrame;
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let ignored = CanFrame::new(0x7E8, &[3, 0x41, 5, 80]).map(|frame| {
    ///     let mut link = Session::new(0x7E8, 1)?;
    ///     let action = Session::receive(&mut link, &frame, 1, 1)?;
    ///     Ok::<_, SessionError>((
    ///         action,
    ///         link.counters().completed,
    ///         Session::receive(&mut link, &frame, 1, 0),
    ///     ))
    /// });
    /// assert_eq!(
    ///     ignored,
    ///     Ok(Ok((
    ///         None,
    ///         0,
    ///         Err(SessionError::Client(TransactionError::Clock))
    ///     ))),
    ///     "unsolicited replies cannot complete a request"
    /// );
    /// ```
    #[inline]
    pub fn receive(
        &mut self,
        frame: &CanFrame,
        epoch: u64,
        now: u64,
    ) -> Result<Option<TxAction>, SessionError> {
        self.clock(now)?;
        let result = self.client.receive(frame, epoch, now);
        let event = self.client_result(result, now)?;
        match event {
            Continue(progress) => Ok(self.event(progress, now)),
            Break(response) => {
                self.positive(&response, now);
                Ok(None)
            }
        }
    }

    /// Accepts exact UART-idle `token` at monotonic `now` in milliseconds. Returns
    /// optional follow-up action or client/clock error; stale/duplicate tokens are rejected
    /// before clock effects. Only the original request's first completion starts reply timing.
    ///
    /// # Errors
    ///
    /// Reject stale tokens before time checks. Regressed clocks, wire faults or invalid transaction state may retire
    /// the request.
    ///
    /// # Panics
    ///
    /// Publishing a changed sample or fault with an exhausted measurement sequence panics before replacing that
    /// observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::client::TransactionError;
    /// use dashboard_core::diagnostics::session::{Session, SessionError};
    /// let result = Session::new(0x7E8, 1).and_then(|mut link| {
    ///     let Some(tx) = link.poll(1)? else {
    ///         return Ok(None);
    ///     };
    ///     let first = Session::tx_completed(&mut link, tx.token, 2)?;
    ///     Ok(Some((
    ///         first,
    ///         Session::tx_completed(&mut link, tx.token, 0),
    ///         link.counters().transmitted,
    ///     )))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok(Some((
    ///         None,
    ///         Err(SessionError::Client(TransactionError::StaleTx)),
    ///         1
    ///     ))),
    ///     "only the original ticket can advance timing"
    /// );
    /// ```
    #[inline]
    pub fn tx_completed(
        &mut self,
        token: TxToken,
        now: u64,
    ) -> Result<Option<TxAction>, SessionError> {
        // The client's stale-token guard precedes its clock guard. Preserve that
        // property so an old completion cannot modify the current transaction.
        let result = self.client.tx_completed(token, now);
        let event = self.client_result(result, now)?;
        self.clock(now)?;
        // Only an accepted completion for the original request starts RTT.
        // Flow-control, duplicate and stale tokens never reset this timestamp.
        if let Some(active) = self.timing.as_mut()
            && active.request_tx == token
            && active.sent_ms.is_none()
            && !matches!(event, Event::Failed { request: _, reason: _ })
        {
            let Some(channel) = self.channels.get_mut(active.index) else {
                return self.client_result(Err(TransactionError::WireFault), now);
            };
            active.sent_ms = Some(now);
            channel.transmitted = channel.transmitted.saturating_add(1);
            self.counters.transmitted = self.counters.transmitted.saturating_add(1);
        }
        Ok(self.event(event, now))
    }

    /// Records terminal `outcome` for scheduled OBD `request` at `now` milliseconds;
    /// optional `failure` quality selects capped exponential retry/backoff and channel fault.
    /// Success resets failures and schedules its period; unknown/non-OBD requests are ignored.
    /// Reply timing is measured only for positive/negative outcomes with a valid send timestamp.
    ///
    /// A reply updates the first histogram before the interrupted second request. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn finish(
        &mut self,
        request: Request,
        now: u64,
        failure: Option<Quality>,
        outcome: Outcome,
    ) {
        let Request::Obd(pid) = request else { return };
        let Some(index) = PIDS.iter().position(|&known| known == pid) else {
            return;
        };
        let reply_ms = self
            .timing
            .take()
            .filter(|active| active.index == index && matches!(outcome, Outcome::Positive | Outcome::Negative))
            .and_then(|active| active.sent_ms)
            .and_then(|sent| now.checked_sub(sent));
        let interval = self.period(index).or_else(|| PERIODS_MS.get(index).copied());
        let configured = self.configuration().is_some();
        let (Some(channel), Some(histogram), Some(slot), Some(period)) = (
            self.channels.get_mut(index),
            self.reply_ms.get_mut(index),
            self.slots.get_mut(index),
            interval,
        ) else {
            // PIDS and all four tables have the same compile-time length.
            // Never schedule another ticket with inconsistent slot ownership.
            self.client.invalidate_transport();
            self.fault_all(Quality::TransportError, now);
            return;
        };
        channel.finish(outcome, reply_ms);
        self.counters.finish(outcome, reply_ms);
        if let Some(ms) = reply_ms
            && !histogram.record(ms)
        {
            // Timing saturation must not abort scheduling or discard a good sample.
            debug_assert!(
                histogram.summary().rejected > 0,
                "a rejected timing must increment its loss counter"
            );
        }
        if let Some(quality) = failure {
            slot.failures = slot.failures.saturating_add(1);
            let backoff = 250_u64 << u32::from(slot.failures.saturating_sub(1).min(5));
            slot.due = now.saturating_add(if configured { backoff.max(period) } else { backoff });
            self.next_query = now.saturating_add(FAILURE_QUIET_MS);
            if let Some(&(_, id)) = CHANNELS.iter().find(|&&(known, _)| known == pid) {
                self.publish_fault(id, quality, now);
            }
        } else {
            slot.failures = 0;
            slot.discovered = index < 3;
            slot.due = now.saturating_add(period);
            self.next_query = now.saturating_add(QUERY_GAP_MS);
        }
        if self.client.requires_new_epoch() {
            self.fault_all(Quality::TransportError, now);
        }
    }

    /// Decodes a correlated positive `response` at monotonic `now` milliseconds. Only
    /// scheduled OBD requests can update capabilities, samples and reply metrics.
    ///
    /// The first capability bitmap admits the coolant query. See
    /// [`discovery_timing_survives_abandoned_coolant_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn positive(
        &mut self,
        response: &Response,
        now: u64,
    ) {
        let Request::Obd(pid) = response.request else {
            return;
        };
        let valid = match obd::decode(pid, response.bytes.as_slice()) {
            Ok(Decoded::Quantity(value)) => {
                self.model
                    .ingest_sample(
                        Sample {
                            value,
                            received_at_ms: response.received_at_ms,
                            sequence: response.generation,
                            source: Source::Obd { ecu: response.ecu, pid },
                        },
                        now,
                    )
                    .is_ok()
            }
            Ok(Decoded::Supported { base, bits }) => {
                let valid = self
                    .capabilities
                    .record_page(response.ecu, response.epoch, base, bits)
                    .is_ok();
                if valid {
                    for (channel_pid, id) in CHANNELS {
                        if self.capabilities.supported(channel_pid) == Support::Unsupported {
                            self.publish_fault(id, Quality::Unsupported, now);
                        }
                    }
                }
                valid
            }
            Err(_) => false,
        };
        self.finish(
            response.request,
            now,
            (!valid).then_some(Quality::InvalidPayload),
            if valid { Outcome::Positive } else { Outcome::Malformed },
        );
    }

    /// Applies client `event` at monotonic `now` in milliseconds. Returns only required
    /// transmit work; negative and failed replies end the request,
    /// updating metrics, quality and schedules. No guessed PID/DID value is published.
    ///
    /// Transmit expiry adds a timeout without a measured response. See
    /// [`unconfirmed_request_timeout_has_no_reply_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/polling.rs).
    fn event(
        &mut self,
        event: Event,
        now: u64,
    ) -> Option<TxAction> {
        match event {
            Event::FlowControl(tx) | Event::Overflow(tx) => return Some(tx),
            Event::Ignored | Event::Pending => {}
            Event::Negative { request, nrc: _ } => {
                self.finish(request, now, Some(Quality::Unknown), Outcome::Negative);
            }
            Event::Failed { request, reason } => {
                let timeout = matches!(
                    reason,
                    Failure::TxTimeout
                        | Failure::ResponseTimeout
                        | Failure::TotalTimeout
                        | Failure::Transport(super::isotp::IsoError::Timeout)
                );
                let quality = if timeout {
                    Quality::TransportError
                } else {
                    Quality::InvalidPayload
                };
                self.finish(
                    request,
                    now,
                    Some(quality),
                    if timeout { Outcome::Timeout } else { Outcome::Malformed },
                );
            }
        }
        None
    }
}

impl fmt::Debug for Session<'_> {
    /// Report session progress without exposing transport data or device identities.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Session")
            .field("cursor", &self.cursor)
            .field("next_query", &self.next_query)
            .field("last_ms", &self.last_ms)
            .field("counters", &self.counters)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// In-memory transaction timing and per-PID telemetry checks without a UART.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Keep a discovery reply separate from a later interrupted coolant request.
    ///
    /// # Errors
    /// Returns an error if channel order, completion latency or interrupted counters diverge.
    #[test]
    fn discovery_timing_survives_abandoned_coolant_request() -> Result<(), Message> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        let first = session.poll(0).checked()?.checked()?;
        check_eq!(first.frame.data(), &[2, 1, 0, 0, 0, 0, 0, 0]);
        check_eq!(session.tx_completed(first.token, 1), Ok(None));
        let unrelated = CanFrame::new(0x7E8, &[3, 0x41, 0x0F, 70]).checked()?;
        check_eq!(session.receive(&unrelated, 1, 2), Ok(None));
        let pending = CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x78]).checked()?;
        check_eq!(session.receive(&pending, 1, 3), Ok(None));
        let reply = CanFrame::new(0x7E8, &[6, 0x41, 0, 8, 0, 0, 0]).checked()?;
        check_eq!(session.receive(&reply, 1, 4), Ok(None));
        let water = session.poll(24).checked()?.checked()?;
        check_eq!(water.frame.data(), &[2, 1, 5, 0, 0, 0, 0, 0]);
        session.transport_fault(25).checked()?;
        check!(session.requires_new_epoch());
        check_eq!(session.poll(26), Err(SessionError::Client(TransactionError::WireFault)));
        let telemetry = session.telemetry();
        let [page, _, _, coolant, _, _, _] = telemetry.channels;
        check_eq!(page.pid, 0);
        check_eq!(page.counters.last_reply_ms, Some(3));
        check_eq!(page.reply_ms.samples, 1);
        check_eq!(coolant.pid, 5);
        check_eq!(coolant.counters.abandoned, 1);
        check_eq!(coolant.counters.transport_faults, 1);
        check_eq!(coolant.reply_ms.samples, 0);
        check_eq!(session.snapshot().quality(SensorId::Water, 26), Quality::TransportError);
        Ok(())
    }

    /// The original transmit budget expires after 100 ms. No UART acknowledgment means no RTT.
    ///
    /// # Errors
    /// Returns an error if the withheld completion advances a sample or leaves the wire usable.
    #[test]
    fn unconfirmed_request_timeout_has_no_reply_time() -> Result<(), Message> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        check!(session.poll(0).checked()?.is_some());
        session.tick(100).checked()?;
        check_eq!(
            session.tick(101),
            Err(SessionError::Client(TransactionError::WireFault))
        );
        let counts = session.channel(0).checked()?;
        check_eq!(counts.timeouts, 1);
        check_eq!(counts.last_reply_ms, None);
        Ok(())
    }
}
