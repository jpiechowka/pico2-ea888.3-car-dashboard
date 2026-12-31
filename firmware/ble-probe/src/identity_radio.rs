//! Explicit identity/collector adapter wiring. One peer and INFO SDU, optional confirmed reads,
//! and link cleanup. Ordinary Inspect in both NGM images sends INFO only at the adapter protocol layer.

use core::cell::{Cell, RefCell};
use core::pin::pin;

use cyw43::bluetooth::BtDriver;
#[cfg(feature = "ngm-collector")]
use dashboard_core::ble::canyonero::collection as protocol;
use dashboard_core::ble::canyonero::{
    CleanupResult,
    Epoch,
    Event as SessionEvent,
    InfoRequest,
    Outcome,
    Session,
    Stage,
    TransportDomain,
    TransportFault,
};
use dashboard_core::ble::termination::normal_reason;
use dashboard_core::discovery::identity::{CANDIDATE_SPSM, ChannelParameters, Update};
#[cfg(feature = "ngm-collector")]
use dashboard_core::discovery::{Action, collection as evidence};
use dashboard_core::discovery::{
    Event,
    FailureReason,
    FailureStage,
    InspectionFailure,
    InspectionItem,
    Peer,
    ProbeError,
    RadioPhase,
    Request,
};
use embassy_futures::select::{Either, select};
use embassy_time::{Instant, Timer};
use trouble_host::l2cap::LeCreditConnResultCode;
use trouble_host::prelude::*;

#[cfg(feature = "ngm-collector")]
use crate::collection_flow;
use crate::errors::failure_reason;
use crate::identity_flow::{self as flow, Clock, FreshEndpoints, Publication, Transport};
use crate::inventory::inventory;
use crate::radio::{HOST_COMMANDS, SERVICE_LIMIT};
use crate::session::inspect_with_events;
use crate::{bridge, radio};

/// Hardware monotonic timer, independent of rendered frame count.
struct Monotonic;

/// Stops active identity/collection work when `revision` changes or that collector is canceled.
///
/// Checks every 10 ms without changing the request. Post-operation waits must use changed instead,
/// so a retained canceled Collect action can publish End and cannot automatically reconnect.
async fn interrupted(revision: u32) {
    while bridge::request().revision == revision && !bridge::request_state::collection_cancelled(revision) {
        Timer::after_millis(10).await;
    }
}

/// Borrowed attempt state retained by the outer lifecycle across canceled futures.
struct Attempt<'owner> {
    /// Single-flight session including first fault and sole raw receive buffer.
    session: &'owner mut Session,
    /// Exact owner token required by every completion.
    epoch: Epoch,
    /// Reliable publication offsets surviving cancellation.
    publication: &'owner mut Publication,
    /// Explicit collector owners retained outside every cancelable connection future.
    #[cfg(feature = "ngm-collector")]
    collection: Option<&'owner mut CollectorAttempt>,
}

/// Collector-only protocol and publication owners; neither is copied into a child future.
#[cfg(feature = "ngm-collector")]
struct CollectorAttempt {
    /// Sole finite command authority and bounded raw receive storage.
    session: protocol::Session,
    /// Queue offsets and observations surviving cancellation until actual cleanup.
    publication: collection_flow::Publication,
}

#[cfg(feature = "ngm-collector")]
impl CollectorAttempt {
    /// Return private protocol and publication state from the same authorized
    /// boot-relative `start_ms`. No command can start before live INFO succeeds.
    const fn new(start_ms: u64) -> Self {
        Self {
            session: protocol::Session::new(),
            publication: collection_flow::Publication::new(start_ms),
        }
    }
}

impl Clock for Monotonic {
    /// Returns boot-relative hardware monotonic milliseconds.
    fn now_ms(&self) -> u64 { Instant::now().as_millis() }

    /// Waits until absolute monotonic `deadline_ms`, returning immediately if already past.
    async fn until(
        &self,
        deadline_ms: u64,
    ) {
        Timer::at(Instant::from_millis(deadline_ms)).await;
    }
}

impl flow::VendorClient
    for &GattClient<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool, SERVICE_LIMIT>
{
    // CLIPPY-LOCAL P022 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "Vendor reads borrow the core0 GATT client service cache"
    )]
    /// Reads fresh `handle` into bounded `bytes`; returns copied length or exact classified error.
    /// Full output is conservatively marked truncated by the portable flow.
    ///
    /// # Errors
    /// Returns the classified ATT or host failure. Cancellation releases the borrowing
    /// future; the client and connection still require their normal cleanup.
    async fn read(
        self,
        handle: u16,
        bytes: &mut [u8],
    ) -> Result<usize, FailureReason> {
        GattClient::read_handle(self, handle, bytes)
            .await
            .map_err(failure_reason)
    }
}

/// One channel owner tied to the selected connection and originating stack.
struct IdentityChannel<'owner, 'stack, 'link> {
    /// Live host stack; no foreign-stack handles can enter this adapter.
    stack: &'owner Stack<'stack, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    /// Selected connection retained by the outer lifecycle through cleanup.
    connection: &'owner Connection<'link, DefaultPacketPool>,
    /// Sole channel owner, absent before successful open or after explicit drop.
    channel: Option<L2capChannel<'owner, DefaultPacketPool>>,
    /// Live bridge generation checked immediately before each collector write.
    #[cfg(feature = "ngm-collector")]
    revision: u32,
}

impl Drop for IdentityChannel<'_, '_, '_> {
    /// Requests channel close before releasing its sole handle; link cleanup is still required.
    fn drop(&mut self) {
        if let Some(channel) = self.channel.as_mut() {
            channel.disconnect();
        }
    }
}

/// Return the exact LE credit-based response value for `code`.
/// Keep this exhaustive with the locked Trouble Host L2CAP result definitions.
const fn refusal_code(code: LeCreditConnResultCode) -> u16 {
    match code {
        LeCreditConnResultCode::Success => 0x0000,
        LeCreditConnResultCode::SpsmNotSupported => 0x0002,
        LeCreditConnResultCode::NoResources => 0x0004,
        LeCreditConnResultCode::InsufficientAuthentication => 0x0005,
        LeCreditConnResultCode::InsufficientAuthorization => 0x0006,
        LeCreditConnResultCode::EncryptionKeyTooShort => 0x0007,
        LeCreditConnResultCode::InsufficientEncryption => 0x0008,
        LeCreditConnResultCode::InvalidSourceId => 0x0009,
        LeCreditConnResultCode::ScidAlreadyAllocated => 0x000A,
        LeCreditConnResultCode::UnacceptableParameters => 0x000B,
    }
}

/// Returns exact L2CAP refusal code from `error`, or its retained ATT/HCI/local classification.
/// `partial_send` records possible request submission; no retry is inferred from the error.
fn transport_error<E>(
    error: BleHostError<E>,
    partial_send: bool,
) -> TransportFault {
    match error {
        BleHostError::BleHost(Error::L2capConnectError(code)) => {
            TransportFault {
                domain: TransportDomain::L2cap,
                code: Some(refusal_code(code)),
                partial_send,
            }
        }
        other @ (BleHostError::Controller(_) | BleHostError::BleHost(_)) => {
            flow::transport_fault(failure_reason(other), partial_send)
        }
    }
}

impl Transport for IdentityChannel<'_, '_, '_> {
    /// Complete pool-owned SDU, with no intermediate copied receive buffer.
    type Sdu = Sdu<<DefaultPacketPool as PacketPool>::Packet>;

    // CLIPPY-LOCAL P023 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "Opening the INFO channel borrows the core0 host stack"
    )]
    /// Open only the configured candidate 129 and return observed local and peer limits.
    ///
    /// # Errors
    /// Returns cancellation, duplicate ownership or transport failure. A connection
    /// owner remains live for link cleanup if opening is canceled.
    async fn open(&mut self) -> Result<ChannelParameters, TransportFault> {
        #[cfg(feature = "ngm-collector")]
        if bridge::request_state::collection_cancelled(self.revision) {
            return Err(flow::transport_fault(FailureReason::InvalidState, false));
        }
        if self.channel.is_some() {
            return Err(flow::transport_fault(FailureReason::InvalidState, false));
        }
        let config = L2capChannelConfig {
            mtu: Some(245),
            mps: Some(247),
            initial_credits: Some(1),
            flow_policy: CreditFlowPolicy::Every(1),
        };
        let channel = L2capChannel::create(self.stack, self.connection, CANDIDATE_SPSM, &config)
            .await
            .map_err(|error| transport_error(error, false))?;
        let parameters = ChannelParameters {
            local_mtu: Some(channel.mtu()),
            local_mps: Some(channel.mps()),
            peer_mtu: Some(channel.peer_mtu()),
            peer_mps: Some(channel.peer_mps()),
            ..flow::offered_parameters()
        };
        self.channel = Some(channel);
        Ok(parameters)
    }

    // CLIPPY-LOCAL P024 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "INFO submission retains the channel tied to the core0 stack"
    )]
    /// Submits the four INFO bytes in `request` as one SDU, returning local completion only.
    ///
    /// # Errors
    /// Returns cancellation, a missing channel or a failed write. A pending write
    /// may already have submitted bytes and must never be retried.
    async fn send(
        &mut self,
        request: InfoRequest,
    ) -> Result<(), TransportFault> {
        #[cfg(feature = "ngm-collector")]
        if bridge::request_state::collection_cancelled(self.revision) {
            return Err(flow::transport_fault(FailureReason::InvalidState, false));
        }
        let channel = self
            .channel
            .as_mut()
            .ok_or_else(|| flow::transport_fault(FailureReason::InvalidState, false))?;
        channel
            .send(self.stack, request.bytes())
            .await
            .map_err(|error| transport_error(error, true))
    }

    // CLIPPY-LOCAL P025 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "INFO reception retains the channel tied to the core0 stack"
    )]
    /// Returns one owned complete SDU, released by the flow before cross-core publication waits.
    ///
    /// # Errors
    /// Returns a missing channel or bounded transport fault. A canceled credit
    /// submission can close the channel and does not authorize reopening it.
    async fn receive(&mut self) -> Result<Self::Sdu, TransportFault> {
        let channel = self
            .channel
            .as_mut()
            .ok_or_else(|| flow::transport_fault(FailureReason::InvalidState, false))?;
        channel
            .receive_sdu(self.stack)
            .await
            .map_err(|error| transport_error(error, false))
    }
}

#[cfg(feature = "ngm-collector")]
impl collection_flow::Transport for IdentityChannel<'_, '_, '_> {
    /// Same pool-owned complete SDU as INFO, on the already open channel.
    type Sdu = Sdu<<DefaultPacketPool as PacketPool>::Packet>;

    /// Checks the existing channel's complete-packet queue without credits, signaling or awaits.
    /// Returns the next complete packet or no packet. The caller drops it before publication.
    ///
    /// # Errors
    /// Returns invalid state for a missing owner or a terminal transport failure.
    fn try_receive(&mut self) -> Result<Option<Self::Sdu>, protocol::Error> {
        let owner = self.channel.as_mut().ok_or(protocol::Error::State)?;
        owner
            .try_receive_sdu(self.stack)
            .map_err(|_link| protocol::Error::Transport)
    }

    /// Return a future borrowing the live channel for both credit directions. Reject
    /// a stale or absent channel synchronously. Only pre-grant pool exhaustion is retryable.
    ///
    /// # Errors
    /// Changed generation, cancellation, lost owner, early ingress or transport failure.
    fn prepare(
        &mut self
    ) -> Result<impl Future<Output = Result<collection_flow::Window, protocol::Error>>, protocol::Error> {
        self.check_collection()?;
        let channel = self.channel.as_mut().ok_or(protocol::Error::State)?;
        let prepare = channel.prepare_response(self.stack);
        Ok(async move {
            match prepare.await {
                Ok(()) => Ok(collection_flow::Window::Ready),
                Err(BleHostError::BleHost(Error::Busy)) => Ok(collection_flow::Window::PoolBusy),
                Err(BleHostError::BleHost(Error::InvalidState)) => Err(protocol::Error::Frame),
                Err(BleHostError::Controller(_) | BleHostError::BleHost(_)) => Err(protocol::Error::Transport),
            }
        })
    }

    // CLIPPY-LOCAL P026 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "Collection sends borrow the channel tied to the core0 stack"
    )]
    /// Validates affine `request` against live `session`, bridge generation and `clock`
    /// immediately before submission. Local completion is recorded before returning even
    /// when late; cancellation retains possible partial effects and never retries bytes.
    ///
    /// # Errors
    /// Returns stale ownership, protocol rejection or cancellation. A transport
    /// failure after marking an attempt leaves submission effects unknown.
    async fn send(
        &mut self,
        request: protocol::Request,
        session: &mut protocol::Session,
        clock: &impl Clock,
    ) -> Result<(), protocol::Error> {
        self.check_collection()?;
        session.validate(request.token(), clock.now_ms())?;
        let channel = self.channel.as_mut().ok_or(protocol::Error::State)?;
        if !channel
            .response_ready(self.stack)
            .map_err(|_link| protocol::Error::Transport)?
        {
            return Err(protocol::Error::Frame);
        }
        session.mark_attempt(request.token(), clock.now_ms())?;
        channel
            .send_prepared(self.stack, request.bytes())
            .await
            .map_err(|_link| protocol::Error::Transport)?;
        session.sent(request.token(), clock.now_ms())
    }

    // CLIPPY-LOCAL P027 — The selected link belongs to the radio task.
    #[expect(
        clippy::future_not_send,
        reason = "Collection receives borrow the channel tied to the core0 stack"
    )]
    /// Receives one packet on the same INFO channel; flow drops it before publication.
    /// Returns the owned SDU.
    ///
    /// # Errors
    /// Channel failures remain distinct from operator cancellation.
    async fn receive(&mut self) -> Result<Self::Sdu, protocol::Error> {
        Transport::receive(self)
            .await
            .map_err(|_link| protocol::Error::Transport)
    }
}

#[cfg(feature = "ngm-collector")]
impl IdentityChannel<'_, '_, '_> {
    /// Return success only for the originating live revision before credit work and submission.
    ///
    /// # Errors
    /// Reject replacement generations and explicit cancellation without starting I/O.
    fn check_collection(&self) -> Result<(), protocol::Error> {
        if bridge::request().revision != self.revision {
            return Err(protocol::Error::Stale);
        }
        if bridge::request_state::collection_cancelled(self.revision) {
            return Err(protocol::Error::Cancelled);
        }
        Ok(())
    }
}

/// Publishes one bounded collector `update` under the originating bridge `revision`.
///
/// Returns a lazy future completing on queue acceptance, not core1 application; cancellation
/// leaves an unqueued update with the caller's resumable publication owner.
#[cfg(feature = "ngm-collector")]
fn emit_collection(
    revision: u32,
    update: evidence::Update,
) -> impl Future<Output = ()> {
    bridge::emit_event(Event::Item {
        revision,
        item: InspectionItem::Collection(update),
    })
}

/// Returns the lazy queue send for identity `update` under selected `revision`.
///
/// No publication occurs before polling. Callers bound active-operation waits
/// and retain final cleanup publication until queue acceptance.
fn emit(
    revision: u32,
    update: Update,
) -> impl Future<Output = ()> {
    bridge::emit_event(Event::Item {
        revision,
        item: InspectionItem::Identity(update),
    })
}

// CLIPPY-LOCAL P028 — The selected link belongs to the radio task.
#[expect(
    clippy::future_not_send,
    reason = "Selected peer inspection borrows the core0 stack and central"
)]
/// Runs one selected `peer` for `request` on `stack`/`central`, retaining `active_inspection`
/// through cleanup and terminal publication.
///
/// Session begins before connect; active I/O
/// races generation cancellation and uses fixed stage deadlines. Terminal evidence
/// publication is reliable and may wait for queue capacity after the cleanup deadline.
/// Inspect remains INFO-only. Only the collector image and explicit Collect action admit
/// the separately bounded collection on this same channel after valid, unlimited INFO.
pub(crate) async fn inspect_peer(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    central: &mut Central<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    request: Request,
    peer: Peer,
    active_inspection: &Cell<Option<u32>>,
) {
    let clock = Monotonic;
    let epoch = Epoch {
        connection: u64::from(request.revision),
        operation: u64::from(request.revision),
        maintenance: 0,
    };
    #[cfg(feature = "ngm-collector")]
    let collect = crate::tool_kind() == crate::ToolKind::NgmCollector
        && matches!(request.action, Action::Collect(selected) if selected == peer);
    #[cfg(feature = "ngm-collector")]
    let mut session = if collect {
        Session::new_for_collection()
    } else {
        Session::new()
    };
    #[cfg(not(feature = "ngm-collector"))]
    let mut session = Session::new();
    let start_ms = clock.now_ms();
    let mut publication = Publication::new(start_ms);
    #[cfg(feature = "ngm-collector")]
    let mut collection = collect.then(|| CollectorAttempt::new(start_ms));
    if session.start(epoch, start_ms).is_err() {
        radio::failed(
            request.revision,
            InspectionFailure::new(FailureStage::Connect, FailureReason::InvalidState),
        )
        .await;
        radio::fault(ProbeError::Transport).await;
    }
    let Some(connect_deadline) = session.deadline_ms() else {
        radio::fault(ProbeError::Transport).await;
    };
    let peers = [radio::selected_address(peer)];
    let config = radio::selected_config(&peers);
    let connect_started = Instant::now();
    let race = {
        let connect = pin!(async {
            radio::state(request.revision, RadioPhase::Connecting, ProbeError::None).await;
            central.connect(&config).await
        });
        let publish = |update| emit(request.revision, update);
        let started = pin!(flow::connect(
            &clock,
            connect_deadline,
            &mut publication,
            &publish,
            connect,
        ));
        // Both operation owners end here before interpreting cancellation or cleanup.
        select(interrupted(request.revision), started).await
    };
    let owner = connection_result(race, &mut session, epoch, &clock, request.revision).await;
    let limited = if let Some(connection) = owner.as_ref() {
        supervise_link(
            stack,
            connection,
            request.revision,
            peers[0],
            connect_started,
            Attempt {
                session: &mut session,
                epoch,
                publication: &mut publication,
                #[cfg(feature = "ngm-collector")]
                collection: collection.as_mut(),
            },
        )
        .await
    } else {
        false
    };
    // A connect failure, peer mismatch or failed Connected transition can
    // precede supervision. Preserve that first observation through teardown.
    #[cfg(feature = "ngm-collector")]
    if let Some(current) = collection.as_mut()
        && let Some(fault) = session.fault()
    {
        current.publication.interrupt(
            &mut current.session,
            epoch,
            fault.at_ms,
            collection_flow::prelude_error(fault.reason),
        );
    }
    // One cleanup continuation retains the connection owner through terminal publication.
    finish(
        stack,
        request.revision,
        owner.as_ref(),
        active_inspection,
        Attempt {
            session: &mut session,
            epoch,
            publication: &mut publication,
            #[cfg(feature = "ngm-collector")]
            collection: collection.as_mut(),
        },
        limited,
    )
    .await;
}

// CLIPPY-LOCAL P029 — The selected link belongs to the radio task.
#[expect(
    clippy::future_not_send,
    reason = "Connected work retains the core0 stack during inventory"
)]
/// Runs fresh inventory and INFO on `stack`/`connection`, publishing under `revision`.
///
/// `connected_at_ms`/`connect_elapsed_ms` preserve actual timing and `mtu_ready` records
/// completed startup. `attempt` retains session/epoch/publication outside
/// this future. Returns vendor-limited evidence or contextual failure; no cleanup is implied.
///
/// # Errors
/// Returns the first inventory, endpoint, transport or publication failure.
/// Cancellation drops the GATT task and channel before link teardown.
async fn connected_work(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
    revision: u32,
    connected_at_ms: u64,
    connect_elapsed_ms: u32,
    mtu_ready: &Cell<bool>,
    attempt: Attempt<'_>,
) -> Result<bool, InspectionFailure> {
    let Attempt {
        session,
        epoch,
        publication,
        #[cfg(feature = "ngm-collector")]
        mut collection,
    } = attempt;
    let clock = Monotonic;
    let discovery_deadline = session
        .deadline_ms()
        .ok_or_else(|| InspectionFailure::new(FailureStage::Inspection, FailureReason::InvalidState))?;
    let mut client_slot = None;
    inspect_with_events(
        pin!(radio::att(
            FailureStage::Mtu,
            pin!(GattClient::<_, _, SERVICE_LIMIT>::new_into(
                stack,
                connection,
                &mut client_slot
            ))
        )),
        async |borrowed| {
            let client = *borrowed;
            mtu_ready.set(true);
            // Construct directly in its pinned residence; avoid moving the enlarged
            // inventory/collection future through another temporary stack slot.
            let work = pin!(async {
                let endpoints = RefCell::new(FreshEndpoints::default());
                let observed = |event: Event| {
                    if let Event::Item { item, revision: _ } = event {
                        endpoints.borrow_mut().observe(&item);
                    }
                    bridge::emit_event(event)
                };
                let inventory = {
                    // Lend the pinned discovery owner to the timer race. Its scope ends
                    // before interpreting the result or advancing session authority.
                    let discovery = pin!(async {
                        radio::state(revision, RadioPhase::Discovering, ProbeError::None).await;
                        radio::link_info(connection, revision, connected_at_ms, connect_elapsed_ms, true).await;
                        flow::publish_stage(session, &clock, &|update| emit(revision, update)).await;
                        inventory(client, revision, &observed).await
                    });
                    flow::before(&clock, discovery_deadline, discovery).await
                };
                let (service_start, handles) =
                    admit_endpoints(inventory, endpoints.into_inner(), session, epoch, &clock)?;
                let mut channel = IdentityChannel {
                    stack,
                    connection,
                    channel: None,
                    #[cfg(feature = "ngm-collector")]
                    revision,
                };
                let limited = flow::run_connected(
                    session,
                    &clock,
                    client,
                    &mut channel,
                    (service_start, handles),
                    publication,
                    &|update| emit(revision, update),
                )
                .await
                .map_err(|reason| InspectionFailure::new(FailureStage::Inspection, reason))?;
                #[cfg(feature = "ngm-collector")]
                if let Some(collector) = collection.as_deref_mut() {
                    // Lend a single in-place future through cancellation. Moving a
                    // prepared response wait here can put the whole owner on MSP.
                    let collecting = pin!(collect_confirmed(
                        collector,
                        session,
                        &epoch,
                        &clock,
                        &mut channel,
                        revision,
                        limited
                    ));
                    collecting.await?;
                }
                Ok(limited)
            });
            match select(work, pin!(client.task())).await {
                Either::First(result) => result,
                Either::Second(result) => {
                    Err(InspectionFailure::new(
                        FailureStage::ClientTask,
                        result.err().map_or(FailureReason::Disconnected, failure_reason),
                    ))
                }
            }
        },
        pin!(radio::connection_events(stack, connection)),
    )
    .await
}

// CLIPPY-LOCAL P030 — The selected link belongs to the radio task.
#[expect(
    clippy::future_not_send,
    reason = "Cleanup retains the core0 host through link teardown"
)]
/// Stops optional `connection` on `stack` and flushes retained `attempt` publication
/// under `revision`, then waits for normal idle within its cleanup
/// deadline.
///
/// `active_inspection` is cleared only after terminal publication. `limited`
/// keeps protected/unavailable/truncated vendor evidence from showing clean success.
/// Never returns on unconfirmed cleanup; the retained operation lease blocks flash mutation.
async fn finish(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    revision: u32,
    connection: Option<&Connection<'_, DefaultPacketPool>>,
    active_inspection: &Cell<Option<u32>>,
    attempt: Attempt<'_>,
    limited: bool,
) {
    let Attempt {
        session,
        epoch,
        publication,
        #[cfg(feature = "ngm-collector")]
        collection,
    } = attempt;
    let clock = Monotonic;
    if bridge::request().revision != revision || bridge::request_state::collection_cancelled(revision) {
        observe(session, epoch, &clock, SessionEvent::Cancel);
    }
    if let Some(link) = connection {
        link.disconnect();
    }
    begin_cleanup(session, epoch, &clock);
    let deadline = session.deadline_ms().unwrap_or_else(|| clock.now_ms());
    let complete = flow::before(
        &clock,
        deadline,
        pin!(async {
            radio::state(revision, RadioPhase::Disconnecting, ProbeError::None).await;
            flow::publish_progress(publication, session, &clock, &|update| emit(revision, update)).await;
            while !stack.connections_idle() {
                Timer::after_millis(10).await;
            }
        }),
    )
    .await
    .is_ok();
    let context = connection.map(radio::connection_context);
    if bridge::request().revision != revision || bridge::request_state::collection_cancelled(revision) {
        observe(session, epoch, &clock, SessionEvent::Cancel);
    }
    let normal = complete
        && context.is_none_or(|terminal| terminal.local_error.is_none() && normal_reason(terminal.disconnect_reason));
    if complete {
        observe(
            session,
            epoch,
            &clock,
            SessionEvent::CleanupComplete(if normal {
                CleanupResult::Clean
            } else {
                CleanupResult::Failed
            }),
        );
    } else {
        observe(session, epoch, &clock, SessionEvent::Tick);
        radio::latch_fault();
    }
    // Original submission timestamps precede cleanup progress. Keep reliable terminal
    // publication ordered even if the timed cleanup flush was canceled midway.
    flow::publish_progress(publication, session, &clock, &|update| emit(revision, update)).await;
    #[cfg(feature = "ngm-collector")]
    if let Some(current) = collection {
        collection_flow::finish(
            &mut current.publication,
            &current.session,
            &clock,
            session.cleanup(),
            &|update| emit_collection(revision, update),
        )
        .await;
    }
    emit(
        revision,
        Update::End {
            at_ms: clock.now_ms(),
            cleanup: session.cleanup(),
        },
    )
    .await;
    if let Some(terminal) = context {
        bridge::emit_event(Event::FailureContext {
            revision,
            context: terminal,
        })
        .await;
    }
    bridge::emit_event(Event::InspectionEnd {
        revision,
        at_ms: clock.now_ms(),
        cleanup_complete: complete,
        disconnect_reason: context.and_then(|terminal| terminal.disconnect_reason),
    })
    .await;
    active_inspection.set(None);
    if !complete {
        radio::fault(ProbeError::Cleanup).await;
    }
    publish_completion(session.outcome(), revision, limited).await;
}

/// Record terminal `event` only for `session`'s current `epoch` at the `clock` observation.
///
/// Cancellation and cleanup can race an earlier fault. Keep the protocol's first
/// failure intact and never retry a rejected event against another generation.
fn observe(
    session: &mut Session,
    epoch: Epoch,
    clock: &Monotonic,
    event: SessionEvent,
) {
    if let Err(rejection) = session.event(epoch, clock.now_ms(), event) {
        flow::verify_rejection(session, rejection);
    }
}
/// Shorten the closing deadline for `session` in `epoch` using `clock`.
/// A transport failure can still be in discovery at the first disconnect. The
/// failure moves it to closing before the final cleanup request.
fn begin_cleanup(
    session: &mut Session,
    epoch: Epoch,
    clock: &Monotonic,
) {
    if let Err(rejection) = session.begin_link_cleanup(epoch, clock.now_ms()) {
        flow::verify_rejection(session, rejection);
    }
}
/// Publish `failure` for `revision` within `session`'s remaining time on `clock`.
///
/// The existing first fault remains authoritative when queue backpressure
/// consumes that deadline. Never restart publication or extend cleanup.
async fn report_before_close(
    session: &Session,
    clock: &Monotonic,
    revision: u32,
    failure: InspectionFailure,
) {
    if let Err(reason) = flow::before(
        clock,
        session.deadline_ms().unwrap_or_else(|| clock.now_ms()),
        pin!(radio::failed(revision, failure)),
    )
    .await
    {
        debug_assert!(
            matches!(reason, FailureReason::Timeout) && session.fault().is_some(),
            "lost primary failure"
        );
    }
}
// CLIPPY-LOCAL P031 — The selected link belongs to the radio task.
#[expect(
    clippy::future_not_send,
    reason = "Link supervision borrows the core0 host and connection"
)]
/// Supervise admitted `connection` on `stack` under `revision` and return the capacity flag.
///
/// Check the exact `selected` address, retaining timing since `connect_started`.
/// The owners borrowed through `attempt` survive the canceled work and retain evidence.
async fn supervise_link(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
    revision: u32,
    selected: Address,
    connect_started: Instant,
    attempt: Attempt<'_>,
) -> bool {
    let Attempt {
        session,
        epoch,
        publication,
        #[cfg(feature = "ngm-collector")]
        mut collection,
    } = attempt;
    let clock = Monotonic;
    let connected_at_ms = clock.now_ms();
    let connect_elapsed_ms = radio::elapsed_ms(connect_started);
    if connection.peer_address() != selected {
        connection.disconnect();
        flow::fail(session, epoch, &clock, FailureReason::PeerMismatch);
        report_before_close(
            session,
            &clock,
            revision,
            InspectionFailure::new(FailureStage::Connect, FailureReason::PeerMismatch),
        )
        .await;
        return false;
    }
    if let Err(rejection) = session.event(epoch, clock.now_ms(), SessionEvent::Connected) {
        flow::verify_rejection(session, rejection);
        return false;
    }
    let mtu_ready = Cell::new(false);
    let result = {
        let work = pin!(connected_work(
            stack,
            connection,
            revision,
            connected_at_ms,
            connect_elapsed_ms,
            &mtu_ready,
            Attempt {
                session,
                epoch,
                publication,
                #[cfg(feature = "ngm-collector")]
                collection: collection.as_deref_mut(),
            }
        ));
        // Select borrows the pinned work; cancellation drops it before cleanup.
        // The outer inspector retains the radio stack-admission boundary.
        select(interrupted(revision), work).await
    };
    // Drop the borrowed work first and freeze the original interruption before
    // link cleanup or queue backpressure can overtake the permit's deadline.
    #[cfg(feature = "ngm-collector")]
    if let Some(current) = collection {
        let cause = match result {
            Either::First(()) => Some(protocol::Error::Cancelled),
            Either::Second(Err(failure)) => {
                Some(collection_flow::inspection_error(
                    failure.reason,
                    session.fault().map(|fault| fault.reason),
                ))
            }
            Either::Second(Ok(_)) => None,
        };
        if let Some(reason) = cause {
            current
                .publication
                .interrupt(&mut current.session, epoch, clock.now_ms(), reason);
        }
    }
    // Stop the live link before any error/evidence publication can wait for capacity.
    connection.disconnect();
    begin_cleanup(session, epoch, &clock);
    let limited = match result {
        Either::First(()) => {
            observe(session, epoch, &clock, SessionEvent::Cancel);
            false
        }
        Either::Second(Err(failure)) => {
            flow::fail(session, epoch, &clock, failure.reason);
            report_before_close(session, &clock, revision, failure).await;
            false
        }
        Either::Second(Ok(limited)) => limited,
    };
    // All GATT, channel and event futures are dropped before link disconnection.
    if let Err(reason) = flow::before(
        &clock,
        session.deadline_ms().unwrap_or_else(|| clock.now_ms()),
        pin!(radio::link_info(
            connection,
            revision,
            connected_at_ms,
            connect_elapsed_ms,
            mtu_ready.get(),
        )),
    )
    .await
    {
        debug_assert!(
            matches!(reason, FailureReason::Timeout),
            "unexpected link publication failure"
        );
    }
    limited
}

/// Return the established owner from `race` after the pinned dialer has dropped.
/// On cancellation or failure, record the terminal observation in `session` for `epoch`.
///
/// The `clock` bounds delivery of failure evidence for the original `revision`.
/// The caller still performs cleanup even if no connection was returned.
async fn connection_result<C, E>(
    race: Either<(), Result<Result<C, BleHostError<E>>, FailureReason>>,
    session: &mut Session,
    epoch: Epoch,
    clock: &Monotonic,
    revision: u32,
) -> Option<C> {
    match race {
        Either::First(()) => {
            observe(session, epoch, clock, SessionEvent::Cancel);
            None
        }
        Either::Second(timed) => {
            match timed.and_then(|link| link.map_err(failure_reason)) {
                Ok(connection) => Some(connection),
                Err(reason) => {
                    flow::fail(session, epoch, clock, reason);
                    report_before_close(
                        session,
                        clock,
                        revision,
                        InspectionFailure::new(FailureStage::Connect, reason),
                    )
                    .await;
                    None
                }
            }
        }
    }
}

/// Return the fresh service start and four read handles from `endpoints` after `inventory`.
///
/// Advance only the selected `epoch` of `session` at the `clock` observation.
///
/// # Errors
/// Returns inventory failure, a capacity-limited inventory, missing endpoints or a rejected transition.
fn admit_endpoints(
    inventory: Result<Result<bool, InspectionFailure>, FailureReason>,
    endpoints: FreshEndpoints,
    session: &mut Session,
    epoch: Epoch,
    clock: &Monotonic,
) -> Result<(u16, [u16; 4]), InspectionFailure> {
    match inventory {
        Ok(Ok(false)) => {}
        Ok(Ok(true)) => {
            return Err(InspectionFailure::new(
                FailureStage::Inspection,
                FailureReason::Capacity,
            ));
        }
        Ok(Err(failure)) => return Err(failure),
        Err(reason) => return Err(InspectionFailure::new(FailureStage::Inspection, reason)),
    }
    let (service_start, handles) = endpoints
        .finish()
        .map_err(|reason| InspectionFailure::new(FailureStage::Characteristics, reason))?;
    let stage = session
        .event(epoch, clock.now_ms(), SessionEvent::Discovered)
        .map_err(|rejection| {
            flow::verify_rejection(session, rejection);
            InspectionFailure::new(FailureStage::Inspection, FailureReason::Timeout)
        })?;
    if stage != Stage::TransportParameters {
        return Err(InspectionFailure::new(
            FailureStage::Inspection,
            FailureReason::InvalidState,
        ));
    }

    Ok((service_start, handles))
}

/// Run the confirmed `collector` only after complete INFO on the same `channel`.
///
/// The authorized `session`, `epoch` and `revision` must still agree. `limited`
/// blocks further work. The original owner retains attempted submissions even
/// if the `clock` expires or the connection is canceled.
///
/// # Errors
/// Returns missing evidence capacity, deadline expiry, protocol or retained-result failure.
#[cfg(feature = "ngm-collector")]
async fn collect_confirmed(
    collector: &mut CollectorAttempt,
    session: &Session,
    epoch: &Epoch,
    clock: &Monotonic,
    channel: &mut impl collection_flow::Transport,
    revision: u32,
    limited: bool,
) -> Result<(), InspectionFailure> {
    if limited || session.fault().is_some() || session.decoder().identity().is_none() {
        return Err(InspectionFailure::new(
            FailureStage::Inspection,
            FailureReason::Capacity,
        ));
    }
    let admission = async || {
        if bridge::request().revision != revision || bridge::request_state::collection_cancelled(revision) {
            return false;
        }
        bridge::COLLECTION_ADMISSION.signal(revision);
        loop {
            let (confirmed, admitted) = bridge::COLLECTION_ADMITTED.wait().await;
            if confirmed == revision {
                return admitted
                    && bridge::request().revision == revision
                    && !bridge::request_state::collection_cancelled(revision);
            }
        }
    };
    let result = {
        let publish = |update| emit_collection(revision, update);
        let active = pin!(collection_flow::run(
            &mut collector.session,
            *epoch,
            clock,
            channel,
            &mut collector.publication,
            &admission,
            &publish,
        ));
        active.await
    };
    result.map_err(|error| {
        InspectionFailure::new(
            FailureStage::Inspection,
            match error {
                protocol::Error::Capacity => FailureReason::Capacity,
                protocol::Error::Timeout => FailureReason::Timeout,
                protocol::Error::Transport
                | protocol::Error::Stale
                | protocol::Error::State
                | protocol::Error::Clock
                | protocol::Error::Cancelled
                | protocol::Error::Frame
                | protocol::Error::Remote(_)
                | protocol::Error::Diagnostic
                | protocol::Error::PendingLimit => FailureReason::Other,
            },
        )
    })?;
    if !collector.publication.successful() {
        return Err(InspectionFailure::new(
            FailureStage::Inspection,
            FailureReason::InvalidValue,
        ));
    }
    Ok(())
}

/// Publish `outcome` for `revision` only after confirmed cleanup and terminal queue acceptance.
///
/// Recheck cancellation after Complete is enqueued. Preserve the `limited`
/// indication when valid vendor reads were unavailable or truncated.
async fn publish_completion(
    outcome: Option<Outcome>,
    revision: u32,
    limited: bool,
) {
    if outcome == Some(Outcome::Success) && !bridge::request_state::collection_cancelled(revision) {
        bridge::emit_event(Event::Complete { revision, limited }).await;
        radio::state(
            revision,
            RadioPhase::Paused,
            if bridge::request_state::collection_cancelled(revision) {
                ProbeError::Transport
            } else if limited {
                ProbeError::Capacity
            } else {
                ProbeError::None
            },
        )
        .await;
    } else {
        radio::state(revision, RadioPhase::Paused, ProbeError::Transport).await;
    }
}
