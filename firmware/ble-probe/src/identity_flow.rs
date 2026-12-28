//! Portable explicit identity-trial sequencing; hardware adapters own link/CoC I/O.

use core::pin::pin;

use dashboard_core::ble::canyonero::{
    DecodeStatus,
    Epoch,
    Event as SessionEvent,
    InfoRequest,
    MAX_FRAME_BYTES,
    Rejected,
    Session,
    Stage,
    TransportDomain,
    TransportFault,
};
use dashboard_core::discovery::identity::{ChannelParameters, Update, VENDOR_UUIDS};
use dashboard_core::discovery::{FailureReason, InfoValue, InspectionItem, Payload, ReadResult, Service};
use trouble_host::att::AttErrorCode;

use crate::errors::device_info_att_result;

/// Fresh bounded endpoint collector; never initialized from saved capture handles.
#[derive(Default)]
pub(crate) struct FreshEndpoints {
    /// Unique fresh FFF1 declaration, absent until observed.
    service: Option<Service>,
    /// Value handles indexed by the four scoped UUIDs; zero means not observed.
    handles: [u16; 4],
    /// Sticky duplicate, property or handle relationship fault.
    invalid: bool,
}

impl FreshEndpoints {
    /// Borrows fresh inventory `item`, copying only scoped endpoint fields; never
    /// retains the input, consumes its publication owner or issues an I/O request.
    pub(crate) fn observe(
        &mut self,
        item: &InspectionItem,
    ) {
        match *item {
            InspectionItem::Service(service) if service.uuid.short() == Some(0xFFF1) => {
                if self.service.is_some() || service.start == 0 || service.end < service.start {
                    self.invalid = true;
                } else {
                    self.service = Some(service);
                }
            }
            InspectionItem::Characteristic(row) => {
                let Some(service) = self.service else {
                    return;
                };
                if row.service_start != service.start {
                    return;
                }
                let duplicate = self.handles.contains(&row.handle);
                let Some((_, slot)) = VENDOR_UUIDS
                    .into_iter()
                    .zip(&mut self.handles)
                    .find(|&(uuid, _)| row.uuid.short() == Some(uuid))
                else {
                    return;
                };
                let after_service = service.start < row.declaration;
                let ordered = after_service && row.declaration < row.handle;
                if *slot != 0 || duplicate || row.properties & 2 == 0 || !ordered || row.handle > service.end {
                    self.invalid = true;
                } else {
                    *slot = row.handle;
                }
            }
            InspectionItem::Service(_)
            | InspectionItem::Collection(_)
            | InspectionItem::Identity(_)
            | InspectionItem::Value(_)
            | InspectionItem::Descriptor(_)
            | InspectionItem::Link(_)
            | InspectionItem::StageComplete(_) => {}
        }
    }

    /// Returns the service start and all four value handles in vendor UUID order.
    ///
    /// # Errors
    /// Invalid or duplicate declarations take precedence over a missing service or handle.
    pub(crate) fn finish(self) -> Result<(u16, [u16; 4]), FailureReason> {
        if self.invalid {
            return Err(FailureReason::InvalidValue);
        }
        let service = self.service.ok_or(FailureReason::NotFound)?;
        if self.handles.contains(&0) {
            return Err(FailureReason::NotFound);
        }
        Ok((service.start, self.handles))
    }
}

/// Common monotonic clock and deadline race for INFO and collection.
#[path = "deadline.rs"]
pub mod deadline;
pub(crate) use self::deadline::{Clock, before};

/// Four explicitly scoped read-only vendor operations, after full standard inventory.
/// Implemented on a shared reference. Copying that reference never clones a GATT client.
pub(crate) trait VendorClient: Copy {
    /// Reads fresh `handle` into `bytes`; returns copied count at most its capacity.
    /// A full buffer is conservatively truncated evidence. Errors preserve ATT codes.
    ///
    /// # Errors
    /// ATT failure or cancellation may leave partial bytes; only successful returned lengths qualify.
    async fn read(
        self,
        handle: u16,
        bytes: &mut [u8],
    ) -> Result<usize, FailureReason>;
}

/// Narrow identity-only transport seam; no arbitrary outbound command is accepted.
pub(crate) trait Transport {
    /// Affine complete receive-SDU owner; borrowing does not copy its packet allocation.
    type Sdu: AsRef<[u8]>;
    /// Opens the single configured candidate129 channel and returns actual parameters.
    ///
    /// # Errors
    /// Errors preserve L2CAP refusal codes; callers abandon the entire link on failure.
    async fn open(&mut self) -> Result<ChannelParameters, TransportFault>;
    /// Submits `request` exactly once as one complete SDU; returns local completion only.
    ///
    /// # Errors
    /// Cancellation/errors may have partial effects and require full link cleanup.
    async fn send(
        &mut self,
        request: InfoRequest,
    ) -> Result<(), TransportFault>;
    /// Returns one owned SDU or a terminal transport error; no copying receive API.
    ///
    /// # Errors
    /// Abandon the channel on link loss or a receive failure. Never retry INFO.
    async fn receive(&mut self) -> Result<Self::Sdu, TransportFault>;
}

/// Publication state retained outside cancelable work, with no duplicate receive payload.
#[derive(Default)]
pub(crate) struct Publication {
    /// Original session start awaiting acknowledgment before any connection work.
    pending_start_ms: Option<u64>,
    /// Final vendor storage, filled in place while unpublished; one read may be in flight.
    vendor: Option<InfoValue>,
    /// True only after a read returned or timed out, until reliable publication completes.
    /// Cancellation during the read leaves this false, so partial bytes never escape.
    vendor_ready: bool,
    /// Actual opened-channel snapshot awaiting acknowledgment before INFO submission.
    pending_channel: Option<ChannelParameters>,
    /// Actual successful local INFO submission time, retained across publication cancellation.
    pending_submitted_ms: Option<u64>,
    /// Prefix bytes already acknowledged by the reliable cross-core emitter.
    raw_bytes: u16,
    /// Received SDU length awaiting reliable metadata publication, if cancellation intervenes.
    pending_sdu: Option<u16>,
}

impl Publication {
    /// Returns publication state retaining boot-relative `started_ms` until Start reaches the queue.
    pub(crate) fn new(started_ms: u64) -> Self {
        Self {
            pending_start_ms: Some(started_ms),
            ..Self::default()
        }
    }

    /// Sends the pending Start through reliable `emit`; cancellation preserves it for cleanup.
    async fn publish_start(
        &mut self,
        emit: impl AsyncFn(Update) + Copy,
    ) {
        if let Some(at_ms) = self.pending_start_ms {
            emit(Update::Start { at_ms }).await;
            self.pending_start_ms = None;
        }
    }
}

/// Publishes retained Start before polling connection `future`, within absolute `deadline_ms`.
///
/// `clock` supplies monotonic time; reliable `emit` acknowledges queue acceptance. On timeout
/// or owner cancellation, `publication` retains an unaccepted Start for terminal flush.
/// Returns the connection result unchanged on completion.
///
/// # Errors
/// A timer win returns Timeout. Dropping work requires owner cleanup.
pub(crate) async fn connect<T>(
    clock: &impl Clock,
    deadline_ms: u64,
    publication: &mut Publication,
    emit: impl AsyncFn(Update) + Copy,
    future: impl Future<Output = T>,
) -> Result<T, FailureReason> {
    before(
        clock,
        deadline_ms,
        pin!(async {
            publication.publish_start(emit).await;
            future.await
        }),
    )
    .await
}

/// Returns the source-configured local offer without inventing observed values.
/// One initial credit matches the stack's bounded backed-credit policy.
pub(crate) const fn offered_parameters() -> ChannelParameters {
    ChannelParameters {
        offered_mtu: 245,
        offered_mps: 247,
        offered_credits: 1,
        local_mtu: None,
        local_mps: None,
        peer_mtu: None,
        peer_mps: None,
        local_cid: None,
        peer_cid: None,
        local_credits: None,
        peer_credits: None,
    }
}

/// Returns transport failure preserving observed ATT/HCI code in `reason` and `partial_send`.
/// Local classifications have no invented numeric code.
pub(crate) fn transport_fault(
    reason: FailureReason,
    partial_send: bool,
) -> TransportFault {
    let (domain, code) = match reason {
        FailureReason::Att(code) => (TransportDomain::Att, Some(u16::from(code))),
        FailureReason::Hci(code) | FailureReason::DisconnectCode(code) => (TransportDomain::Hci, Some(u16::from(code))),
        FailureReason::Controller
        | FailureReason::Hardware(_)
        | FailureReason::Timeout
        | FailureReason::Disconnected
        | FailureReason::Capacity
        | FailureReason::HciDecode
        | FailureReason::UnexpectedResponse
        | FailureReason::InvalidValue
        | FailureReason::Codec
        | FailureReason::InvalidState
        | FailureReason::NotFound
        | FailureReason::Unsupported
        | FailureReason::Busy
        | FailureReason::Other
        | FailureReason::DeclarationLength
        | FailureReason::DeclarationOrder
        | FailureReason::ValueHandle
        | FailureReason::PeerMismatch => (TransportDomain::Local, None),
    };
    TransportFault {
        domain,
        code,
        partial_send,
    }
}

/// Records owner `reason` in `session` for `epoch` at current `clock` time, preserving first fault.
/// An expired whole-stage deadline is recorded as `TimedOut` before a local transport fault.
pub(crate) fn fail(
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    reason: FailureReason,
) {
    record_fault(session, epoch, clock.now_ms(), transport_fault(reason, false));
}

/// Reports `fault` at boot-relative `now_ms` only to the matching active `session` and `epoch`.
///
/// The session checks time before processing this event, so expiry or reversal wins.
/// An obsolete attempt must leave its successor untouched.
fn record_fault(
    session: &mut Session,
    epoch: Epoch,
    now_ms: u64,
    fault: TransportFault,
) {
    if let Err(rejection) = session.event(epoch, now_ms, SessionEvent::TransportFailed(fault)) {
        verify_rejection(session, rejection);
    }
}

/// Verifies that `session` preserved the terminal `rejection` or did not own the attempt.
///
/// # Panics
/// Debug builds reject impossible admission errors and unrecorded active time faults.
pub(crate) fn verify_rejection(
    session: &Session,
    rejection: Rejected,
) {
    debug_assert!(
        matches!(rejection, Rejected::StaleEpoch | Rejected::NotActive)
            || (rejection == Rejected::Faulted && session.fault().is_some()),
        "unexpected terminal event rejection"
    );
}

/// Returns the completed I/O value from the timer race in `outcome`.
///
/// # Errors
/// Routes a local timeout or the exact peer fault to `session` for `epoch` at `clock` time.
/// Keep the coarse caller classification separate from the recorded transport details.
fn io_result<T>(
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    outcome: Result<Result<T, TransportFault>, FailureReason>,
) -> Result<T, FailureReason> {
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(fault)) => {
            record_fault(session, epoch, clock.now_ms(), fault);
            Err(FailureReason::Other)
        }
        Err(reason) => {
            fail(session, epoch, clock, reason);
            Err(reason)
        }
    }
}

/// Publishes the current `session` stage/fault at `clock` time through `emit`.
/// Finished is represented as Closing here; the owner's subsequent End owns terminal status.
pub(crate) async fn publish_stage(
    session: &Session,
    clock: &impl Clock,
    emit: impl AsyncFn(Update) + Copy,
) {
    emit(Update::Stage {
        stage: if session.stage() == Stage::Finished {
            Stage::Closing
        } else {
            session.stage()
        },
        at_ms: clock.now_ms(),
        fault: session.fault(),
    })
    .await;
}

/// Publishes pending Start, vendor/channel/send observations, SDU metadata and retained `session`
/// bytes through reliable `emit`, in that order. Flush before newer cleanup Stage timestamps.
///
/// Updates `publication` only after each completion. Cancellation can resume from
/// the same offset; no SDU is copied into a second carry buffer. Returns after all
/// retained bytes have reached the cross-core queue, not after storage persistence.
pub(crate) async fn publish_pending(
    publication: &mut Publication,
    session: &Session,
    emit: impl AsyncFn(Update) + Copy,
) {
    publication.publish_start(emit).await;
    if publication.vendor_ready
        && let Some(value) = publication.vendor
    {
        emit(Update::Vendor(value)).await;
        publication.vendor_ready = false;
        publication.vendor = None;
    }
    if let Some(parameters) = publication.pending_channel {
        emit(Update::Channel(parameters)).await;
        publication.pending_channel = None;
    }
    if let Some(at_ms) = publication.pending_submitted_ms {
        emit(Update::RequestSubmitted { at_ms }).await;
        publication.pending_submitted_ms = None;
    }
    if let Some(length) = publication.pending_sdu {
        emit(Update::Sdu { length }).await;
        publication.pending_sdu = None;
    }
    // The decoder retains a monotonic prefix bounded by one 245-byte frame.
    const { assert!(MAX_FRAME_BYTES <= 0xFFFF, "publication offsets must fit u16") };
    let raw = session.decoder().raw();
    let pending = raw.split_at(usize::from(publication.raw_bytes).min(raw.len())).1;
    for chunk in pending.chunks(64) {
        let bytes = Payload::new(chunk);
        emit(Update::Chunk {
            offset: publication.raw_bytes,
            bytes,
        })
        .await;
        publication.raw_bytes = publication.raw_bytes.saturating_add(u16::from(bytes.len));
    }
}

/// Flushes retained `publication` observations from `session` through `emit` before
/// publishing the current stage at `clock` time.
///
/// This order preserves an earlier
/// successful submission timestamp during cleanup. Cancellation remains resumable.
pub(crate) async fn publish_progress(
    publication: &mut Publication,
    session: &Session,
    clock: &impl Clock,
    emit: impl AsyncFn(Update) + Copy,
) {
    publish_pending(publication, session, emit).await;
    publish_stage(session, clock, emit).await;
}

/// Runs scoped reads, candidate channel, one INFO submission and bounded reply assembly.
///
/// `session` must be in `TransportParameters` after complete fresh standard inventory;
/// `endpoints` comes only from `FreshEndpoints`. `clock`, `client`, `transport`
/// and reliable `emit` are I/O seams; `publication` survives cancellation for cleanup flush.
/// Returns whether vendor reads were protected, unavailable or truncated.
///
/// # Errors
/// Invalid setup, timeout, transport failure or malformed reply stops the attempt.
/// First detailed transport/protocol fault is retained in the session.
/// Final INFO publication uses the original reply deadline, including a post-completion
/// clock check; a longer collector Closing allowance never extends queue backpressure.
/// Timed operations stay pinned here until each await statement ends, releasing losing
/// work before fault handling or another operation without moving its future through the timer.
/// Caller must cancel/drop all client/channel work and confirm full normal link cleanup.
pub(crate) async fn run_connected(
    session: &mut Session,
    clock: &impl Clock,
    client: impl VendorClient,
    transport: &mut impl Transport,
    endpoints: (u16, [u16; 4]),
    publication: &mut Publication,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<bool, FailureReason> {
    if session.stage() != Stage::TransportParameters {
        return Err(FailureReason::InvalidState);
    }
    let epoch = session.epoch().ok_or(FailureReason::InvalidState)?;
    let limited = read_vendor(session, clock, client, endpoints, publication, emit).await?;
    if session
        .event(epoch, clock.now_ms(), SessionEvent::ParametersReady)
        .is_err()
    {
        return Err(FailureReason::Timeout);
    }
    let open_deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
    let opened = before(
        clock,
        open_deadline,
        pin!(async {
            publish_stage(session, clock, emit).await;
            emit(Update::Channel(offered_parameters())).await;
            transport.open().await
        }),
    )
    .await;
    publication.pending_channel = Some(io_result(session, epoch, clock, opened)?);
    if session
        .event(epoch, clock.now_ms(), SessionEvent::ChannelOpened)
        .is_err()
    {
        return Err(FailureReason::Timeout);
    }
    let send_deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
    let send = before(
        clock,
        send_deadline,
        pin!(async {
            publish_pending(publication, session, emit).await;
            publish_stage(session, clock, emit).await;
            // The session keeps the rejection cause. No SDU was submitted.
            let Ok(request) = session.take_request(epoch, clock.now_ms()) else {
                return Err(transport_fault(FailureReason::InvalidState, false));
            };
            transport.send(request).await?;
            publication.pending_submitted_ms = Some(clock.now_ms());
            Ok(())
        }),
    )
    .await;
    io_result(session, epoch, clock, send)?;
    if session.event(epoch, clock.now_ms(), SessionEvent::InfoSent).is_err() {
        return Err(FailureReason::Timeout);
    }
    let deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
    let publication_result = before(
        clock,
        deadline,
        pin!(async {
            publish_pending(publication, session, emit).await;
            publish_stage(session, clock, emit).await;
        }),
    )
    .await;
    if let Err(reason) = publication_result {
        fail(session, epoch, clock, reason);
        return Err(reason);
    }
    receive_reply(session, epoch, clock, transport, publication, emit).await?;
    Ok(limited)
}

/// Reads the four fresh handles in `endpoints` using `client`, sharing the absolute stage budget.
/// Returns true for a protected, unavailable or full-buffer value.
///
/// # Errors
/// A failed read or expired `clock` ends the stage. Preserve the observed result in
/// `publication` until `emit` accepts it, even when `session` has entered cleanup.
async fn read_vendor(
    session: &mut Session,
    clock: &impl Clock,
    client: impl VendorClient,
    endpoints: (u16, [u16; 4]),
    publication: &mut Publication,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<bool, FailureReason> {
    let epoch = session.epoch().ok_or(FailureReason::InvalidState)?;
    let (service_start, handles) = endpoints;
    let mut limited = false;
    for (uuid, handle) in VENDOR_UUIDS.into_iter().zip(handles) {
        let started = clock.now_ms();
        let deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
        let read_deadline = started.saturating_add(3_000).min(deadline);
        publication.vendor_ready = false;
        let observation = publication.vendor.insert(InfoValue {
            service_start,
            handle,
            uuid,
            value: Payload::empty(),
            result: ReadResult::Error,
            failure: None,
            elapsed_ms: 0,
        });
        let read = before(
            clock,
            read_deadline,
            pin!(client.read(handle, &mut observation.value.bytes)),
        )
        .await;
        let (result, failure) = match read {
            Ok(Ok(len))
                if len <= observation.value.bytes.len()
                    && let Ok(count) = u8::try_from(len) =>
            {
                observation.value.len = count;
                observation.value.truncated = len == observation.value.bytes.len();
                observation.value.bytes.split_at_mut(len).1.fill(0);
                limited |= observation.value.truncated;
                (ReadResult::Ok, None)
            }
            Ok(Err(FailureReason::Att(code))) => {
                limited = true;
                let result = device_info_att_result(AttErrorCode::new(code));
                (result, Some(FailureReason::Att(code)))
            }
            Ok(Ok(_)) => (ReadResult::Error, Some(FailureReason::InvalidValue)),
            Ok(Err(reason)) | Err(reason) => (ReadResult::Error, Some(reason)),
        };
        if failure.is_some() {
            observation.value.bytes.fill(0);
        }
        observation.result = result;
        observation.failure = failure;
        observation.elapsed_ms = u32::try_from(clock.now_ms().saturating_sub(started)).unwrap_or(u32::MAX);
        publication.vendor_ready = true;
        let late = clock.now_ms() >= read_deadline;
        // A timed-out value is evidence even when the whole-stage deadline expired.
        let terminal = if result == ReadResult::Error {
            Some(failure.unwrap_or(FailureReason::Other))
        } else {
            late.then_some(FailureReason::Timeout)
        };
        if let Some(reason) = terminal {
            fail(session, epoch, clock, reason);
        }
        let publish_deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
        let published = before(
            clock,
            publish_deadline,
            pin!(publish_pending(publication, session, emit)),
        )
        .await;
        if let Err(reason) = published {
            fail(session, epoch, clock, reason);
            return Err(reason);
        }
        if let Some(reason) = terminal {
            return Err(reason);
        }
    }
    Ok(limited)
}

/// Returns after a complete INFO reply from `transport` is retained by `session` and `emit`.
///
/// # Errors
/// Fails on a malformed SDU, transport fault, stale `epoch` or late `clock` sample.
/// An interrupted queue write resumes from `publication` during cleanup, never by resending INFO.
async fn receive_reply(
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    transport: &mut impl Transport,
    publication: &mut Publication,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<(), FailureReason> {
    loop {
        let deadline = session.deadline_ms().ok_or(FailureReason::InvalidState)?;
        let received = before(clock, deadline, pin!(transport.receive())).await;
        let sdu = io_result(session, epoch, clock, received)?;
        let bytes = sdu.as_ref();
        publication.pending_sdu = Some(u16::try_from(bytes.len()).unwrap_or(u16::MAX));
        let parsed = session.receive(epoch, clock.now_ms(), bytes);
        // The decoder owns the retained prefix before any publication can suspend.
        drop(sdu);
        // Parsing valid INFO enters Closing, but its cleanup/collector allowance must
        // not extend this reply's publication budget or permit a late collector handoff.
        let published = before(clock, deadline, pin!(publish_pending(publication, session, emit))).await;
        if let Err(reason) = published {
            fail(session, epoch, clock, reason);
            return Err(reason);
        }
        // before retains a completed future's effects even if its poll crossed the
        // deadline. Keep that evidence, then refuse to advance authority when late.
        if clock.now_ms() >= deadline {
            fail(session, epoch, clock, FailureReason::Timeout);
            return Err(FailureReason::Timeout);
        }
        // Closing may have a later deadline, but its monotonic-clock guard still
        // applies before a completed INFO result can hand off to another owner.
        let Ok(stage) = session.event(epoch, clock.now_ms(), SessionEvent::Tick) else {
            return Err(FailureReason::Timeout);
        };
        match (parsed, stage) {
            (Ok(DecodeStatus::NeedMore), Stage::AwaitingInfo) => {}
            (Ok(DecodeStatus::Complete), Stage::Closing) => return Ok(()),
            (Err(_), _) => return Err(FailureReason::InvalidValue),
            (Ok(_), _) => return Err(FailureReason::InvalidState),
        }
    }
}
