//! Generation-checked discovery UI state; returns radio requests without performing I/O.
use core::fmt;

use super::{
    Advertisement,
    Catalog,
    ConnectionFailureContext,
    Device,
    FailureReason,
    FailureStage,
    FaultLatch,
    Inspection,
    InspectionFailure,
    InspectionItem,
    Peer,
    ProbeDiagnostics,
    ReadResult,
    ScanDiagnostics,
};
use crate::ble::termination::normal_reason;
use crate::health::restarts::BootEvidence;

/// Last acknowledged radio-owner phase; UI requests initially enter `Stopping`.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Event, Probe, ProbeError, RadioPhase};
/// let mut probe = Probe::new();
/// probe.event(Event::State {
///     revision: 1,
///     phase: RadioPhase::Scanning,
///     error: ProbeError::None,
/// });
/// assert_eq!(probe.state().phase, RadioPhase::Scanning, "active scan");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioPhase {
    /// Radio initialization has not yet acknowledged scanning.
    Starting,
    /// Advertising reports may be admitted for the current scan request.
    Scanning,
    /// Radio is idle with scanning paused.
    Paused,
    /// Prior operation must stop before the new request can run.
    Stopping,
    /// Explicit selected-peer connection is pending.
    Connecting,
    /// Connected peer's allowlisted inventory is being collected.
    Discovering,
    /// Connection teardown is pending acknowledgment.
    Disconnecting,
    /// Radio cannot accept ordinary inspection until recovery.
    Fault,
}
/// Coarse UI error; detailed operation and termination evidence is stored separately.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Probe, ProbeError};
/// let probe = Probe::new();
/// assert_eq!(probe.state().error, ProbeError::None, "no initial error");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// No current operation error.
    None,
    /// Controller scan processing failed.
    Scan,
    /// Selected-peer connection attempt failed.
    Connect,
    /// Operation deadline expired.
    Timeout,
    /// GATT enumeration/read or declaration admission failed.
    Discovery,
    /// Bounded resources prevented complete evidence retention.
    Capacity,
    /// Link ended before a clean result was established.
    Disconnected,
    /// Radio teardown did not complete successfully.
    Cleanup,
    /// Controller transport or request-generation exhaustion prevented progress.
    Transport,
    /// Selected peer was stale or the connected identity did not match.
    InvalidPeer,
}
/// Desired radio-owner operation, acted on only after prior work is stopped.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Action, Peer};
/// let peer = Peer {
///     address: [1; 6],
///     random: true,
/// };
/// let inspect = Action::Inspect(peer);
/// assert_eq!(inspect.peer(), Some(peer), "fixed peer");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start or pause advertising scans.
    Scan(
        /// True starts scanning; false pauses it.
        bool,
    ),
    /// Connect to exactly the explicitly selected address and address type.
    Inspect(
        /// Immutable peer identity for this request.
        Peer,
    ),
    /// Separately confirmed fixed ECU reads; admitted only by the collector image.
    Collect(
        /// Fresh explicitly confirmed peer; never restored from a capture.
        Peer,
    ),
}
impl Action {
    /// Returns the selected peer for either explicit connection action, or None for scans.
    /// This accessor does not authorize collection or turn saved evidence into a request.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Action, Peer};
    /// let peer = Peer {
    ///     address: [1; 6],
    ///     random: true,
    /// };
    /// let scan = Action::Scan(true);
    /// let read = Action::Inspect(peer);
    /// assert_eq!(scan.peer(), None, "scan has no target");
    /// assert_eq!(read.peer(), Some(peer), "preserved address type");
    /// ```
    #[must_use = "Use the exact peer address and type for the requested operation."]
    #[inline]
    pub const fn peer(self) -> Option<Peer> {
        match self {
            Self::Inspect(peer) | Self::Collect(peer) => Some(peer),
            Self::Scan(_) => None,
        }
    }
}
/// Monotonic request identity used to reject queued results from replaced operations.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Action, Request};
/// let request = Request::INITIAL;
/// assert_eq!(request.revision, 1, "first generation");
/// assert_eq!(
///     request.action,
///     Action::Scan(true),
///     "scan without connecting"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    /// Nonzero generation; checked increments never wrap or reuse an old generation.
    pub revision: u32,
    /// Desired scan/inspection operation for this generation.
    pub action: Action,
}
impl Request {
    /// Boot request: start scanning at generation one, with no automatic connection.
    pub const INITIAL: Self = Self {
        revision: 1,
        action: Action::Scan(true),
    };
}
/// Radio-owner result; every variant carries the request generation that produced it.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Event, Probe, ProbeError, RadioPhase};
/// let mut probe = Probe::new();
/// let old = Event::State {
///     revision: 0,
///     phase: RadioPhase::Fault,
///     error: ProbeError::Transport,
/// };
/// assert!(
///     matches!(
///         old,
///         Event::State {
///             revision: 0,
///             phase: RadioPhase::Fault,
///             error: ProbeError::Transport
///         }
///     ),
///     "stale fault"
/// );
/// probe.event(old);
/// assert_eq!(
///     probe.state().phase,
///     RadioPhase::Starting,
///     "old events ignored"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub enum Event {
    /// Controller advertising report, admitted only while the matching request scans.
    Report {
        /// Originating request generation.
        revision: u32,
        /// Owned report including its own receipt timestamp.
        report: Advertisement,
    },
    /// Acknowledged owner phase and coarse error.
    State {
        /// Originating request generation.
        revision: u32,
        /// Owner's observed lifecycle state.
        phase: RadioPhase,
        /// Current owner error; `None` does not clear an already recorded detailed failure.
        error: ProbeError,
    },
    /// Candidate inventory item for an explicit inspection.
    Item {
        /// Originating request generation.
        revision: u32,
        /// Owned evidence validated again by inventory admission.
        item: InspectionItem,
    },
    /// Enumeration ended; clean completion still requires all stages and no losses/errors.
    Complete {
        /// Originating request generation.
        revision: u32,
        /// Producer hit a limit; adds one omission and prevents complete status.
        limited: bool,
    },
    /// Detailed operation failure; the first one is retained through teardown.
    Failure {
        /// Originating request generation.
        revision: u32,
        /// Failure stage/reason and optional query/timing evidence.
        failure: InspectionFailure,
    },
    /// Independent receive-task and termination evidence that may arrive after enumeration.
    FailureContext {
        /// Originating request generation.
        revision: u32,
        /// Local ingress error and controller disconnect reason, independently optional.
        context: ConnectionFailureContext,
    },
    /// Inspection lifecycle ended, with explicit cleanup and terminal-link evidence.
    InspectionEnd {
        /// Originating request generation.
        revision: u32,
        /// Boot-relative end time in milliseconds.
        at_ms: u64,
        /// Radio owner acknowledged that connection cleanup completed.
        cleanup_complete: bool,
        /// Controller HCI reason, absent when no terminal link event was observed.
        disconnect_reason: Option<u8>,
    },
}

impl Event {
    /// Return the originating request generation without copying its evidence payload.
    /// The radio-to-UI queue and live model both reject stale generations.
    ///
    /// ```
    /// use dashboard_core::discovery::Event;
    /// let message = Event::Complete {
    ///     revision: 42,
    ///     limited: false,
    /// };
    /// assert_eq!(message.revision(), 42, "original revision");
    /// ```
    #[inline]
    #[must_use = "Check the generation before admitting evidence"]
    pub const fn revision(&self) -> u32 {
        match *self {
            Self::Report { revision, report: _ }
            | Self::State {
                revision,
                phase: _,
                error: _,
            }
            | Self::Item { revision, item: _ }
            | Self::Failure { revision, failure: _ }
            | Self::FailureContext { revision, context: _ }
            | Self::InspectionEnd {
                revision,
                at_ms: _,
                cleanup_complete: _,
                disconnect_reason: _,
            }
            | Self::Complete { revision, limited: _ } => revision,
        }
    }
}

/// Normalized UI input; physical hold/debounce recognition occurs outside this model.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Input, Probe};
/// let mut probe = Probe::new();
/// assert!(probe.input(Input::Click, 1).is_none(), "no peer");
/// ```
#[derive(Clone, Copy, Debug)]
pub enum Input {
    /// Move selection/page with clamping, without wrapping.
    Rotate(
        /// Signed number of normalized encoder steps.
        i32,
    ),
    /// Request a fresh selected-peer GATT inspection, or confirm the currently
    /// visible, unexpired collector prompt; busy/stale contexts reject it.
    Click,
    /// Collector-only B hold: show confirmation; never sends or confirms by itself.
    Collect,
    /// Leave a pending collection confirmation before entering another UI workflow.
    DismissCollection,
    /// X: fresh advertisement or global scan diagnostics; Inspect from peer details.
    Details,
    /// Leave details and resume scanning, or toggle scan pause from the list.
    Back,
    /// Clear catalogue/inspection and request scanning; diagnostic fault evidence is retained.
    Recover,
}
/// Top-level probe display selection.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Probe, Screen};
/// let probe = Probe::new();
/// assert_eq!(probe.state().screen, Screen::List, "boot list");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Stable-order peer list.
    List,
    /// Selected-peer evidence or global scan/fault diagnostics.
    Details,
    /// Local explicit consent for active fixed ECU reads; no radio command yet.
    CollectionConfirm,
}
/// Short-lived consent context, invalid after navigation, peer/revision change or clock reversal.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{
///     Advertisement,
///     CollectionConfirmation,
///     Input,
///     Peer,
///     Probe,
///     RadioPhase,
///     ReportKind,
/// };
/// let mut probe: Probe = {
///     let mut scanner = Probe::new();
///     scanner.state_mut().collection_enabled = true;
///     scanner.state_mut().phase = RadioPhase::Scanning;
///     scanner
/// };
/// # let peer = Peer {
/// #     address: [1; 6],
/// #     random: true,
/// # };
/// # probe.state_mut().catalog.observe(Advertisement::new(
/// #     peer,
/// #     ReportKind::Connectable,
/// #     -55,
/// #     &[],
/// #     1,
/// # ));
/// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
/// let confirmation: Option<CollectionConfirmation> = probe.collection_confirmation();
/// assert!(confirmation.is_some(), "consent still required");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct CollectionConfirmation {
    /// Nonzero prompt instance, never reused within this model lifetime.
    id: u32,
    /// Successful transfer observation, absent before this exact prompt reaches the panel driver.
    presented_at_ms: Option<u64>,
    /// Exact selected address/type when the prompt was opened.
    peer: Peer,
    /// Radio generation whose visible peer selection prompted consent.
    revision: u32,
    /// Monotonic prompt-open time in boot milliseconds.
    started_at_ms: u64,
    /// Exclusive prompt deadline, fifteen seconds after opening; checked without wrapping.
    expires_at_ms: u64,
}
/// Single-owner discovery state shared by firmware controls and host tests/rendering.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Input, Probe};
/// let mut probe = Probe::new();
/// assert!(
///     probe.input(Input::Rotate(1), 0).is_none(),
///     "navigation only"
/// );
/// assert_eq!(probe.state().selected, 0, "empty list");
/// ```
pub struct Probe {
    /// Radio observations and UI state, excluding local consent and its sequence.
    state: ProbeState,
    /// Ephemeral local prompt; never serialized or restored as send authority.
    collection_confirmation: Option<CollectionConfirmation>,
    /// Checked prompt sequence; separate from radio revision because opening a prompt performs no I/O.
    collection_prompt_sequence: u32,
    /// Back requested cancellation without discarding this collection's terminal evidence generation.
    cancel_collection: bool,
}

/// Discovery observations and screen controls. Changing these fields creates no radio permit.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Probe, ProbeState, Screen};
/// let probe = Probe::new();
/// let state: &ProbeState = probe.state();
/// assert_eq!(state.screen, Screen::List, "start on the peer list");
/// ```
pub struct ProbeState {
    /// True for the separately selected INFO or collector image. Display/evidence policy;
    /// this flag cannot authorize I/O, select a peer or qualify an adapter response.
    pub identity_mode: bool,
    /// Collector image exposes a separate confirmation. Radio also enforces the linked tool kind.
    pub collection_enabled: bool,
    /// Bounded peers in first-admission order.
    pub catalog: Catalog,
    /// Current explicit inspection or empty fresh-advertisement view.
    pub inspection: Inspection,
    /// Zero-based catalogue selection; zero also represents an empty catalogue.
    pub selected: usize,
    /// Requested detail page, clamped to 0..=4095 by input; renderer handles actual page count.
    pub page: usize,
    /// Active list/details UI screen.
    pub screen: Screen,
    /// Last radio-owner phase, or locally entered stopping/fault state.
    pub phase: RadioPhase,
    /// Current coarse error; detailed failures survive later no-error state events.
    pub error: ProbeError,
    /// External fault latch snapshot; input recovery does not clear it here.
    pub fault_latch: FaultLatch,
    /// Observed/configured radio bus frequency in hertz, or unavailable.
    pub radio_bus_hz: Option<u32>,
    /// Retained boot/reset evidence, or unavailable; not a proven reset cause.
    pub boot: Option<BootEvidence>,
    /// First detailed failure for the current request, if any.
    pub failure: Option<InspectionFailure>,
    /// First observed local receive failure and first termination reason.
    pub failure_context: ConnectionFailureContext,
    /// Current generation and desired radio action.
    pub request: Request,
    /// Producer-supplied count of reports lost before model admission.
    pub dropped_reports: u32,
    /// Producer-supplied count of malformed reports.
    pub malformed_reports: u32,
    /// Global scan-error evidence retained across catalogue recovery.
    pub scan_diagnostics: ScanDiagnostics,
    /// Last supplied encoder connectivity status; not a presence probe.
    pub encoder_connected: bool,
    /// Current physical diagnostic observations; unavailable values stay optional.
    pub diagnostics: ProbeDiagnostics,
}
impl Default for Probe {
    /// Returns the initial scanning request with empty evidence and unavailable diagnostics.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Probe {
    /// Returns boot state at generation one: empty list, starting phase, scan requested,
    /// no failures, and no fabricated hardware measurements. Performs no radio I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// let probe = Probe::new();
    /// assert!(
    ///     probe.state().catalog.devices().is_empty(),
    ///     "no previous peer"
    /// );
    /// assert!(
    ///     !probe.state().collection_enabled,
    ///     "no collection by default"
    /// );
    /// ```
    #[must_use = "Retain the probe for user input and radio observations."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            collection_confirmation: None,
            collection_prompt_sequence: 0,
            cancel_collection: false,
            state: ProbeState {
                identity_mode: false,
                collection_enabled: false,
                catalog: Catalog::new(),
                inspection: Inspection::new(),
                selected: 0,
                page: 0,
                screen: Screen::List,
                phase: RadioPhase::Starting,
                error: ProbeError::None,
                fault_latch: FaultLatch::EMPTY,
                radio_bus_hz: None,
                boot: None,
                failure: None,
                failure_context: ConnectionFailureContext {
                    local_error: None,
                    disconnect_reason: None,
                },
                request: Request::INITIAL,
                dropped_reports: 0,
                malformed_reports: 0,
                scan_diagnostics: ScanDiagnostics::new(),
                encoder_connected: false,
                diagnostics: ProbeDiagnostics {
                    fps: None,
                    work: [None; 2],
                    ram: None,
                    stacks: [None; 2],
                },
            },
        }
    }

    /// Return the catalogue, inspection and UI state by reference without copying the fixed stores.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// let probe = Probe::new();
    /// assert!(probe.state().catalog.devices().is_empty(), "no peers yet");
    /// ```
    #[must_use = "Read the current UI and peer observations."]
    #[inline]
    pub const fn state(&self) -> &ProbeState { &self.state }

    /// Return mutable model state. Consent, its sequence and cancellation remain private.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// let mut probe = Probe::new();
    /// probe.state_mut().encoder_connected = true;
    /// assert!(probe.state().encoder_connected, "reported connected");
    /// ```
    #[inline]
    pub const fn state_mut(&mut self) -> &mut ProbeState { &mut self.state }

    /// Returns whether Back requested cancellation while preserving this collection generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// assert!(
    ///     !Probe::new().cancel_collection(),
    ///     "no pending cancellation at boot"
    /// );
    /// ```
    #[must_use = "Check cancellation before continuing the collection."]
    #[inline]
    pub const fn cancel_collection(&self) -> bool { self.cancel_collection }

    /// Returns a snapshot of the active local prompt, or None before opening or after dismissal.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// assert!(
    ///     Probe::new().collection_confirmation().is_none(),
    ///     "no prompt at boot"
    /// );
    /// ```
    #[must_use = "Check whether the local prompt is still active."]
    #[inline]
    pub const fn collection_confirmation(&self) -> Option<CollectionConfirmation> { self.collection_confirmation }

    /// Returns `self`'s selected peer by bounds-checked index, or `None` for an empty/invalid selection.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Probe;
    /// let probe = Probe::new();
    /// assert!(probe.selected_device().is_none(), "nothing discovered");
    /// ```
    #[must_use = "Check whether the current selection identifies a known peer."]
    #[inline]
    pub fn selected_device(&self) -> Option<&Device> { self.state.catalog.devices().get(self.state.selected) }

    /// Revokes any pending collection prompt without changing radio intent or retained evidence.
    /// Returns unit; entering slots or navigation must call this before accepting later clicks.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// probe.dismiss_collection();
    /// assert!(probe.collection_confirmation().is_none(), "consent removed");
    /// ```
    #[inline]
    pub fn dismiss_collection(&mut self) {
        self.collection_confirmation = None;
        if self.state.screen == Screen::CollectionConfirm {
            self.state.screen = Screen::List;
        }
    }

    /// Returns the current prompt instance for an immutable frame tag, or None outside confirmation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// assert_eq!(probe.collection_prompt_id(), Some(1), "first prompt");
    /// probe.dismiss_collection();
    /// assert_eq!(probe.collection_prompt_id(), None, "dismissed");
    /// ```
    #[must_use = "Use this identifier to acknowledge only the displayed prompt."]
    #[inline]
    pub fn collection_prompt_id(&self) -> Option<u32> {
        self.collection_confirmation
            .as_ref()
            .filter(|_| self.state.screen == Screen::CollectionConfirm)
            .map(|prompt| prompt.id)
    }

    /// Records actual successful driver transfer for prompt `id` at boot-relative `at_ms`.
    /// Old/replaced/expired prompt frames grant no consent. This is not an LCD scanout measurement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// probe.collection_presented(2, 3);
    /// assert!(!probe.collection_click_allowed(4), "stale receipt");
    /// probe.collection_presented(1, 5);
    /// assert!(probe.collection_click_allowed(6), "matching receipt");
    /// ```
    #[inline]
    pub fn collection_presented(
        &mut self,
        id: u32,
        at_ms: u64,
    ) {
        if self.state.screen == Screen::CollectionConfirm
            && let Some(prompt) = self.collection_confirmation.as_mut()
            && prompt.id == id
            && at_ms >= prompt.started_at_ms
            && at_ms < prompt.expires_at_ms
            && prompt.presented_at_ms.is_none()
        {
            prompt.presented_at_ms = Some(at_ms);
        }
    }

    /// Returns whether a click observed at `at_ms` strictly follows this prompt's transfer.
    /// Hardware queues preserve the edge timestamp so old queued clicks never authorize traffic.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// probe.collection_presented(1, 3);
    /// assert!(!probe.collection_click_allowed(3), "same tick");
    /// assert!(probe.collection_click_allowed(4), "fresh click");
    /// assert!(!probe.collection_click_allowed(15_002), "expired");
    /// ```
    #[must_use = "Confirm only with a fresh click after presentation."]
    #[inline]
    pub fn collection_click_allowed(
        &self,
        at_ms: u64,
    ) -> bool {
        self.collection_confirmation.as_ref().is_some_and(|prompt| {
            prompt.presented_at_ms.is_some_and(|shown| at_ms > shown) && at_ms < prompt.expires_at_ms
        })
    }

    /// Applies `input` observed at `observed_at_ms` using current boot time `now_ms`.
    /// A confirmation click queued before its exact frame completed, or from a future
    /// timestamp, is ignored. Returns only the same checked intent changes as [`Self::input`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// probe.collection_presented(1, 3);
    /// assert!(
    ///     probe.input_observed(Input::Click, 2, 4).is_none(),
    ///     "queued before display"
    /// );
    /// assert!(
    ///     probe.input_observed(Input::Click, 5, 5).is_some(),
    ///     "fresh confirmation"
    /// );
    /// ```
    #[inline]
    pub fn input_observed(
        &mut self,
        input: Input,
        observed_at_ms: u64,
        now_ms: u64,
    ) -> Option<Request> {
        if self.state.screen == Screen::CollectionConfirm
            && matches!(input, Input::Click)
            && (observed_at_ms > now_ms || !self.collection_click_allowed(observed_at_ms))
        {
            return None;
        }
        self.input(input, now_ms)
    }

    /// Expires consent at exclusive deadline, backwards time, changed generation/peer or busy phase.
    /// `now_ms` is boot-monotonic milliseconds. No radio request or storage operation is produced.
    /// Keeps the expired confirmation screen until deliberate navigation so clicks on an
    /// old physical frame cannot fall through to ordinary Inspect before a repaint.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
    /// let mut probe: Probe = {
    ///     let mut scanner = Probe::new();
    ///     scanner.state_mut().collection_enabled = true;
    ///     scanner.state_mut().phase = RadioPhase::Scanning;
    ///     scanner
    /// };
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: true,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -55,
    /// #     &[],
    /// #     1,
    /// # ));
    /// assert!(probe.input(Input::Collect, 2).is_none(), "prompt only");
    /// probe.expire_collection(15_002);
    /// assert!(
    ///     probe.collection_confirmation().is_none(),
    ///     "exact expiry revokes consent"
    /// );
    /// assert!(
    ///     probe.input(Input::Click, 15_003).is_none(),
    ///     "no fallback inspection"
    /// );
    /// ```
    #[inline]
    pub fn expire_collection(
        &mut self,
        now_ms: u64,
    ) {
        if self.collection_confirmation.is_some_and(|confirmation| {
            !self.state.collection_enabled
                || now_ms < confirmation.started_at_ms
                || now_ms >= confirmation.expires_at_ms
                || self.state.request.revision != confirmation.revision
                || !matches!(self.state.phase, RadioPhase::Scanning | RadioPhase::Paused)
                || self.selected_device().is_none_or(|device| {
                    device.peer != confirmation.peer || now_ms < device.last_seen_ms || device.age_ms(now_ms) > 30_000
                })
        }) {
            self.collection_confirmation = None;
        }
    }

    /// Retains `failure` only if `self` has no earlier detailed failure, resetting its
    /// detail page then. Always invalidates inventory completion; returns unit.
    ///
    /// A late capacity error revokes a completed inventory. See
    /// [`terminal_context_can_reveal_a_failure_after_inventory_completed`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_failures.rs).
    const fn record_failure(
        &mut self,
        failure: InspectionFailure,
    ) {
        // Preserve the operation's first cause through later teardown evidence.
        if self.state.failure.is_none() {
            self.state.failure = Some(failure);
            self.state.error = failure.error();
            self.state.page = 0;
        }
        self.state.inspection.complete = false;
    }

    /// Returns a new checked generation for `action`, putting `self` into `Stopping`
    /// and clearing request-local errors. On generation exhaustion returns `None`
    /// and enters transport fault without reusing an identity or clearing earlier evidence.
    ///
    /// Recovery at the maximum revision faults without wrapping. See
    /// [`request_exhaustion_never_reuses_old_generation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery.rs).
    fn issue(
        &mut self,
        action: Action,
    ) -> Option<Request> {
        let Some(revision) = self.state.request.revision.checked_add(1) else {
            self.state.phase = RadioPhase::Fault;
            self.state.error = ProbeError::Transport;
            return None;
        };
        self.state.request = Request { revision, action };
        self.cancel_collection = false;
        self.state.phase = RadioPhase::Stopping;
        self.state.error = ProbeError::None;
        self.state.failure = None;
        self.state.failure_context = ConnectionFailureContext::default();
        Some(self.state.request)
    }

    /// Opens a fresh 15-second confirmation at boot time `now_ms` without issuing a request.
    /// A stale peer sets the error and exhausted IDs or timestamps leave the screen unchanged.
    ///
    /// Requesting collection shows prompt 1 without connecting. See
    /// [`stale_prompt_receipt_does_not_authorize_collection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/model.rs).
    #[inline]
    fn prompt_collection(
        &mut self,
        now_ms: u64,
    ) {
        if !self.state.collection_enabled
            || !matches!(self.state.phase, RadioPhase::Scanning | RadioPhase::Paused)
            || self.collection_confirmation.is_some()
        {
            return;
        }
        let Some(device) = self.selected_device() else {
            return;
        };
        if now_ms < device.last_seen_ms || device.age_ms(now_ms) > 30_000 {
            self.state.error = ProbeError::InvalidPeer;
            return;
        }
        let Some(id) = self.collection_prompt_sequence.checked_add(1) else {
            return;
        };
        let Some(expires_at_ms) = now_ms.checked_add(15_000) else {
            return;
        };
        let peer = device.peer;
        self.collection_prompt_sequence = id;
        self.collection_confirmation = Some(CollectionConfirmation {
            id,
            presented_at_ms: None,
            peer,
            revision: self.state.request.revision,
            started_at_ms: now_ms,
            expires_at_ms,
        });
        self.state.screen = Screen::CollectionConfirm;
    }

    /// Bounds the live detail cursor in `self` after one input edge. Page zero
    /// always exists, so it needs no evidence walk. Saved pages wrap separately.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Probe, page_count};
    /// let mut model = Probe::new();
    /// model.state_mut().page = usize::MAX;
    /// model.clamp_live_page();
    /// assert!(
    ///     model.state().page < page_count(&model),
    ///     "cursor is in range"
    /// );
    /// ```
    #[inline]
    pub fn clamp_live_page(&mut self) {
        if self.state.page != 0 {
            self.state.page = self.state.page.min(super::page_count(self).saturating_sub(1));
        }
    }

    /// Moves the selected device or details page by signed encoder `delta`.
    /// Clamps at the last available row or page 4095 without changing radio intent.
    ///
    /// A positive step at a huge page number clamps to 4095. See
    /// [`extreme_cursors_clamp_without_changing_radio_intent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/model.rs).
    fn rotate(
        &mut self,
        delta: i32,
    ) {
        let Ok(step) = isize::try_from(delta) else {
            return;
        };
        if self.state.screen == Screen::List {
            self.state.selected = self
                .state
                .selected
                .saturating_add_signed(step)
                .min(self.state.catalog.devices().len().saturating_sub(1));
        } else {
            self.state.page = self.state.page.saturating_add_signed(step).min(4095);
        }
    }

    /// Applies normalized `input` at boot-relative `now_ms` milliseconds to `self`.
    /// Returns a radio request only when scan/inspection/confirmed collection intent changes; navigation,
    /// ignored busy inputs, missing selection and peers older than 30 seconds return `None`.
    /// Ordinary inspection age saturates on time reversal; collection consent is revoked.
    /// A fresh inspection clears old inventory;
    /// recovery clears catalogue/inspection but retains global diagnostics and fault latch.
    /// Request overflow faults without wrapping; preceding UI mutations remain applied.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Input, Probe};
    /// let mut probe = Probe::new();
    /// assert!(probe.input(Input::Click, 1).is_none(), "no selected peer");
    /// assert!(probe.input(Input::Back, 2).is_some(), "pause scan");
    /// ```
    #[inline]
    pub fn input(
        &mut self,
        input: Input,
        now_ms: u64,
    ) -> Option<Request> {
        // An expired confirmation click must not fall through to ordinary Inspect.
        let was_confirmation = self.state.screen == Screen::CollectionConfirm;
        self.expire_collection(now_ms);
        if was_confirmation && matches!(input, Input::Click) {
            if !self.collection_click_allowed(now_ms) {
                return None;
            }
            let confirmation = self.collection_confirmation.take()?;
            self.state.inspection.clear();
            self.state.inspection.started_at_ms = Some(now_ms);
            self.state.screen = Screen::Details;
            self.state.page = 0;
            return self.issue(Action::Collect(confirmation.peer));
        }
        if was_confirmation && !matches!(input, Input::Collect) {
            self.dismiss_collection();
            if matches!(input, Input::Back) {
                return None;
            }
        }
        match input {
            Input::DismissCollection => {
                self.dismiss_collection();
                None
            }
            Input::Collect => {
                self.prompt_collection(now_ms);
                None
            }
            Input::Rotate(delta) => {
                self.rotate(delta);
                None
            }
            Input::Click => {
                if matches!(
                    self.state.phase,
                    RadioPhase::Connecting
                        | RadioPhase::Discovering
                        | RadioPhase::Disconnecting
                        | RadioPhase::Stopping
                        | RadioPhase::Fault
                ) {
                    return None;
                }
                let device = self.selected_device()?;
                if device.age_ms(now_ms) > 30_000 {
                    self.state.error = ProbeError::InvalidPeer;
                    return None;
                }
                let peer = device.peer;
                self.state.inspection.clear();
                self.state.inspection.started_at_ms = Some(now_ms);
                self.state.screen = Screen::Details;
                self.state.page = 0;
                self.issue(Action::Inspect(peer))
            }
            Input::Details => {
                if self.state.screen == Screen::Details {
                    return self.input(Input::Click, now_ms);
                }
                if self.selected_device().is_none()
                    && self.state.scan_diagnostics.last.is_none()
                    && self.state.fault_latch == FaultLatch::EMPTY
                {
                    return None;
                }
                self.state.screen = Screen::Details;
                self.state.page = 0;
                // This is a fresh advertisement view, not a cached GATT result.
                // The renderer must not present this empty inspection as failed.
                self.state.inspection.clear();
                self.issue(Action::Scan(false))
            }
            Input::Back => {
                if matches!(self.state.request.action, Action::Collect(_))
                    && !matches!(self.state.phase, RadioPhase::Paused | RadioPhase::Fault)
                {
                    self.cancel_collection = true;
                    self.state.inspection.complete = false;
                    self.state.phase = RadioPhase::Disconnecting;
                    // Keep this evidence generation until actual cleanup and terminal publication.
                    return None;
                }
                if self.state.screen == Screen::Details {
                    self.state.screen = Screen::List;
                    self.state.page = 0;
                    self.issue(Action::Scan(true))
                } else {
                    self.issue(Action::Scan(!matches!(self.state.request.action, Action::Scan(true))))
                }
            }
            Input::Recover => {
                self.state.catalog = Catalog::new();
                self.state.inspection.clear();
                self.state.selected = 0;
                self.state.page = 0;
                self.state.screen = Screen::List;
                self.issue(Action::Scan(true))
            }
        }
    }

    /// Applies owned `event` to `self` only for the current request generation, returning unit.
    /// Scan reports require active scan intent; inventory events require inspection intent.
    /// Clean enumeration requires all four stages, no error, and no omitted/malformed items.
    /// Late local/abnormal disconnect evidence revokes completion while retaining the first
    /// failure. Cleanup acknowledgment is separate; admitted GAP names may be cached only
    /// for the exact requested peer with a non-reversing inspection end timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Event, Probe, ProbeError, RadioPhase};
    /// let mut probe = Probe::new();
    /// probe.event(Event::State {
    ///     revision: 1,
    ///     phase: RadioPhase::Fault,
    ///     error: ProbeError::Scan,
    /// });
    /// assert_eq!(probe.state().error, ProbeError::Scan, "scan error recorded");
    /// ```
    #[inline]
    pub fn event(
        &mut self,
        event: Event,
    ) {
        self.event_ref(&event);
    }

    /// Stores cleanup observations at boot time `at_ms` for the active peer.
    /// Records `disconnect_reason` when known. A confirmed `cleanup_complete`
    /// with a missing or abnormal link termination latches a failure.
    ///
    /// Disconnect code 0x16 at 25 ms allows a clean end. See
    /// [`maximum_inventory_and_identity_evidence_fit_existing_envelope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_identity.rs).
    #[inline]
    fn finish_inspection(
        &mut self,
        at_ms: u64,
        cleanup_complete: bool,
        disconnect_reason: Option<u8>,
    ) {
        if let Some(peer) = self.state.request.action.peer()
            && self.state.inspection.started_at_ms.is_some_and(|start| start <= at_ms)
        {
            // Only admitted allowlisted reads from this request can name
            // this exact peer. The read remains separately inspectable.
            if let Some(value) = self.state.inspection.values.iter().find(|entry| {
                entry.uuid == 0x2A00
                    && entry.result == ReadResult::Ok
                    && !entry.value.truncated
                    && !entry.value.as_slice().is_empty()
            }) {
                self.state.catalog.remember_gap_name(peer, &value.value, at_ms);
            }
        }
        self.state.inspection.ended_at_ms = Some(at_ms);
        self.state.inspection.cleanup_complete = cleanup_complete;
        self.state.inspection.disconnect_reason = disconnect_reason;
        self.state.failure_context.disconnect_reason =
            self.state.failure_context.disconnect_reason.or(disconnect_reason);
        // No reason is expected for a failed/canceled create without a
        // link. A connected attempt requires terminal reason evidence.
        if cleanup_complete
            && (self.state.inspection.link.is_some() || disconnect_reason.is_some())
            && !normal_reason(disconnect_reason)
        {
            self.record_failure(InspectionFailure::new(
                FailureStage::ConnectionEvents,
                disconnect_reason.map_or(FailureReason::Disconnected, FailureReason::DisconnectCode),
            ));
        }
    }

    /// Applies borrowed `event` with the same generation and state checks as [`Self::event`].
    /// Copies only admitted payloads into resident state; the event borrow ends on return.
    /// Does not publish a request, retain queue storage or perform I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Event, Probe, ProbeError, RadioPhase};
    /// let mut probe = Probe::new();
    /// let old = Event::State {
    ///     revision: 0,
    ///     phase: RadioPhase::Fault,
    ///     error: ProbeError::Transport,
    /// };
    /// probe.event_ref(&old);
    /// assert_eq!(
    ///     probe.state().error,
    ///     ProbeError::None,
    ///     "prior revision rejected"
    /// );
    /// ```
    #[inline]
    pub fn event_ref(
        &mut self,
        event: &Event,
    ) {
        self.event_from::<true, true>(event);
    }

    /// Process borrowed `event` only within this image's live radio capabilities.
    /// `IDENTITY` admits adapter evidence. `COLLECTION` additionally requires
    /// identity, matching live configuration and a current Collect request. These
    /// bounds never authorize I/O. Old generations remain inert. Saved records
    /// are decoded separately even on a standard-only image.
    ///
    /// ```
    /// use dashboard_core::discovery::{Event, Probe, ProbeError, RadioPhase};
    /// let mut probe = Probe::new();
    /// probe.event_from::<false, false>(&Event::State {
    ///     revision: 1,
    ///     phase: RadioPhase::Scanning,
    ///     error: ProbeError::None,
    /// });
    /// assert_eq!(
    ///     probe.state().phase,
    ///     RadioPhase::Scanning,
    ///     "standard producer"
    /// );
    /// ```
    #[inline]
    pub fn event_from<const IDENTITY: bool, const COLLECTION: bool>(
        &mut self,
        event: &Event,
    ) {
        if event.revision() != self.state.request.revision {
            return;
        }
        match *event {
            Event::Report { report, revision } => {
                self.scan_report(revision, &report, None);
            }
            Event::State {
                phase,
                error,
                revision: _,
            } => {
                self.state.phase = phase;
                self.state.error = if error == ProbeError::None {
                    self.state.failure.map_or(error, InspectionFailure::error)
                } else {
                    error
                };
                if self.state.error != ProbeError::None {
                    self.state.inspection.complete = false;
                }
            }
            Event::Failure { failure, revision: _ } if self.state.request.action.peer().is_some() => {
                self.record_failure(failure);
            }
            Event::Item { item, revision: _ } if self.state.request.action.peer().is_some() => {
                if matches!(item, InspectionItem::Collection(_))
                    && (!self.state.identity_mode
                        || !self.state.collection_enabled
                        || !matches!(self.state.request.action, Action::Collect(_)))
                    || matches!(item, InspectionItem::Identity(_)) && !self.state.identity_mode
                {
                    self.state.inspection.malformed = self.state.inspection.malformed.saturating_add(1);
                } else {
                    self.state.inspection.accept_live::<IDENTITY, COLLECTION>(&item);
                }
            }
            Event::FailureContext { context, revision: _ } if self.state.request.action.peer().is_some() => {
                let first = &mut self.state.failure_context;
                first.local_error = first.local_error.or(context.local_error);
                first.disconnect_reason = first.disconnect_reason.or(context.disconnect_reason);
                // The receive fault can arrive after the inventory's last await.
                // Even a normal local-host reason cannot hide that failure.
                if let Some(reason) = context.local_error.or_else(|| {
                    context
                        .disconnect_reason
                        .filter(|&code| !normal_reason(Some(code)))
                        .map(FailureReason::DisconnectCode)
                }) {
                    self.record_failure(InspectionFailure::new(FailureStage::ConnectionEvents, reason));
                }
            }
            Event::Complete { limited, revision: _ } if self.state.request.action.peer().is_some() => {
                if limited {
                    self.state.inspection.omitted = self.state.inspection.omitted.saturating_add(1);
                }
                self.state.inspection.complete = !self.cancel_collection
                    && !limited
                    && self.state.error == ProbeError::None
                    && self.state.failure.is_none()
                    && self.state.inspection.stages.iter().all(|&complete| complete)
                    && self.state.inspection.omitted == 0
                    && self.state.inspection.malformed == 0;
            }
            Event::InspectionEnd {
                at_ms,
                cleanup_complete,
                disconnect_reason,
                revision: _,
            } if self.state.request.action.peer().is_some() => {
                self.finish_inspection(at_ms, cleanup_complete, disconnect_reason);
            }
            Event::Item { revision: _, item: _ }
            | Event::Complete {
                revision: _,
                limited: _,
            }
            | Event::Failure {
                revision: _,
                failure: _,
            }
            | Event::FailureContext {
                revision: _,
                context: _,
            }
            | Event::InspectionEnd {
                revision: _,
                at_ms: _,
                cleanup_complete: _,
                disconnect_reason: _,
            } => {}
        }
    }

    /// Admits a borrowed `report` only during an enabled scan for `revision`.
    ///
    /// A supplied `invalid` callback observes malformed framing before catalogue
    /// changes. Unsupported reports and stale generations have no effects.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Peer, Probe, ReportKind};
    /// let mut probe = Probe::new();
    /// let peer = Peer {
    ///     address: [1; 6],
    ///     random: false,
    /// };
    /// let frame = Advertisement::new(peer, ReportKind::Connectable, -20, &[], 0);
    /// probe.scan_report(0, &frame, None);
    /// assert!(probe.selected_device().is_none(), "late report");
    /// probe.scan_report(1, &frame, None);
    /// assert!(probe.selected_device().is_some(), "current scan");
    /// ```
    #[inline]
    pub fn scan_report(
        &mut self,
        revision: u32,
        report: &Advertisement,
        invalid: Option<&dyn Fn()>,
    ) {
        if self.state.request.revision == revision && self.state.request.action == Action::Scan(true) {
            self.state.catalog.observe_checked(report, invalid);
        }
    }
}

impl fmt::Debug for ProbeState {
    /// Report the selected tool and radio status without logging peer identity.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("ProbeState")
            .field("identity_mode", &self.identity_mode)
            .field("collection_enabled", &self.collection_enabled)
            .field("phase", &self.phase)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Probe {
    /// Report the selected tool and radio status without logging peer identity.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Probe")
            .field("identity_mode", &self.state.identity_mode)
            .field("collection_enabled", &self.state.collection_enabled)
            .field("phase", &self.state.phase)
            .field("error", &self.state.error)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Input edge cases where a public cursor lies outside normal UI bounds.
mod tests {
    use super::{Input, Probe, Screen};

    /// Rotating past the largest signed cursor clamps without overflowing.
    ///
    /// # Panics
    /// Fails if rotation issues radio traffic or leaves a cursor out of range.
    #[test]
    fn extreme_cursors_clamp_without_changing_radio_intent() {
        let mut probe = Probe::new();
        probe.state_mut().screen = Screen::Details;
        probe.state_mut().page = usize::MAX >> 1_u32;
        assert_eq!(probe.input(Input::Rotate(1), 0), None);
        assert_eq!(probe.state().page, 4095);
        assert_eq!(probe.input(Input::Rotate(i32::MIN), 0), None);
        assert_eq!(probe.state().page, 0);
        probe.state_mut().screen = Screen::List;
        probe.state_mut().selected = usize::MAX;
        assert_eq!(probe.input(Input::Rotate(i32::MAX), 0), None);
        assert_eq!(probe.state().selected, 0);
    }

    /// A fresh confirmation needs a displayed prompt and a later click for this exact peer.
    ///
    /// # Panics
    /// Fails if a stale presentation or the next input can bypass the consent window.
    #[test]
    fn stale_prompt_receipt_does_not_authorize_collection() {
        use super::{Action, Advertisement, Peer, RadioPhase};
        use crate::discovery::ReportKind;
        let mut probe = Probe::new();
        probe.state_mut().collection_enabled = true;
        probe.state_mut().phase = RadioPhase::Scanning;
        let peer = Peer {
            address: [4; 6],
            random: true,
        };
        probe
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[], 1));
        assert_eq!(probe.input(Input::Collect, 2), None);
        assert_eq!(probe.collection_prompt_id(), Some(1));
        probe.collection_presented(2, 3);
        assert_eq!(probe.input(Input::Click, 4), None);
        probe.collection_presented(1, 5);
        assert_eq!(probe.input_observed(Input::Click, 5, 6), None);
        assert_eq!(
            probe.input_observed(Input::Click, 6, 6).map(|request| request.action),
            Some(Action::Collect(peer))
        );
    }
}
