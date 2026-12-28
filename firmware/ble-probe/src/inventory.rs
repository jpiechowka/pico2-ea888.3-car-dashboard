//! Bounded read-only inventory orchestration shared with native flow regressions.
//! Procedures follow [GATT](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html)
//! and [ATT](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/attribute-protocol--att-.html).
//! A timeout abandons this connection: never reuse a bearer for an unknown old response.
use core::ops::ControlFlow;
use core::pin::pin;

use dashboard_core::discovery::{
    Characteristic,
    Descriptor as ProbeDescriptor,
    Event,
    FailureReason,
    FailureStage,
    InfoValue,
    InspectionFailure,
    InspectionItem,
    InventoryStage,
    Payload,
    ReadResult,
    RejectedDeclaration,
    Service,
    Uuid as ProbeUuid,
    characteristic_from_wire,
    descriptor_range,
    may_read,
};
use embassy_time::{Duration, Instant, with_timeout};
use heapless::Vec;
use trouble_host::att::AttErrorCode;
use trouble_host::prelude::Uuid;

use crate::errors::device_info_att_result;

/// I/O boundary only; the production adapter calls the locked GATT procedures.
pub(crate) trait ServiceRecord {
    /// Returns a bounded service range/UUID snapshot or invalid-value evidence;
    /// no new ATT transaction is issued by this conversion.
    ///
    /// # Errors
    /// Malformed service UUID bytes prevent publication of this row.
    fn snapshot(&self) -> Result<Service, FailureReason>;
}
impl ServiceRecord for Service {
    /// Returns this already-decoded service unchanged; callers supply valid ranges.
    fn snapshot(&self) -> Result<Service, FailureReason> { Ok(*self) }
}
/// Narrow read-only GATT seam; production relies on the locked client's ordered,
/// bounded callback and copied-length guarantees rather than raw ATT bytes.
///
/// Implemented on borrowed clients. Procedures copy only the reference, so
/// discovery never moves the pinned client or implies cross-core ownership.
pub(crate) trait InventoryClient: Copy {
    /// Service handle whose snapshot preserves admitted inclusive handle bounds.
    type Service: ServiceRecord;
    // Fill caller-owned storage; the timed wrapper returns only a small status.
    /// Fills caller-owned `output` with at most 24 discovered primary services.
    /// Returns failure instead of silently treating capacity exhaustion as complete.
    async fn services(
        self,
        output: &mut Vec<Self::Service, 24>,
    ) -> Result<(), FailureReason>;
    /// Enumerates `uuid` over inclusive `start`..=`end`, passing ordered, in-range,
    /// nonzero handles and borrowed values to `callback`. Returns Some(()) when
    /// callback breaks, None on normal exhaustion, or a transport/protocol error.
    /// Callback bytes must not escape; valid prefixes may be delivered before error.
    async fn read_by_type(
        self,
        start: u16,
        end: u16,
        uuid: &Uuid,
        callback: impl FnMut(u16, &[u8]) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason>;
    /// Enumerates inclusive `start`..=`end`, passing strictly increasing in-range
    /// nonzero handle/UUID pairs to `callback`. Returns Some(()) for callback break,
    /// None for normal exhaustion, or failure after any already accepted prefix.
    async fn find_information(
        self,
        start: u16,
        end: u16,
        callback: impl FnMut(u16, Uuid) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason>;
    /// Reads `handle` into bounded `bytes`, using blobs when needed. Returns the
    /// copied prefix length, bounded by the destination, or an ATT/transport error;
    /// a full buffer may be truncated and must not claim a complete value.
    async fn read_handle(
        self,
        handle: u16,
        bytes: &mut [u8],
    ) -> Result<usize, FailureReason>;
}
/// Returns monotonic elapsed milliseconds since `started`, saturated at the 32-bit limit.
fn elapsed_ms(started: Instant) -> u32 {
    u32::try_from(Instant::now().duration_since(started).as_millis()).unwrap_or(u32::MAX)
}
/// Awaits `future` for at most three seconds and returns its value or a failure
/// annotated with `stage` and saturated elapsed milliseconds.
///
/// # Errors
/// Returns the original host failure or a timeout. After timeout the caller
/// must abandon and clean up this connection before starting any new work.
async fn att<T>(
    stage: FailureStage,
    future: impl Future<Output = Result<T, FailureReason>>,
) -> Result<T, InspectionFailure> {
    let started = Instant::now();
    let result = with_timeout(Duration::from_secs(3), future)
        .await
        .unwrap_or(Err(FailureReason::Timeout));
    result.map_err(|reason| {
        let mut failure = InspectionFailure::new(stage, reason);
        failure.elapsed_ms = Some(elapsed_ms(started));
        failure
    })
}
/// Queries `client` and publishes events through `emit` under `revision`.
/// Returns true when capacity prevented a complete inventory.
///
/// Bounds are 24 services, 64 characteristics, 128 descriptors and 16 allowed
/// reads of at most 64 bytes. Valid prefixes survive later failure. Only the
/// standard read allowlist is queried; protected values never trigger pairing.
/// Event backpressure is excluded from recorded operation duration but still
/// consumes the caller's overall inspection deadline.
///
/// # Errors
/// Returns the failing stage and available query context. Rows published
/// before failure remain valid observations. Discard the connection on timeout.
pub(crate) async fn inventory<Client, Emit>(
    client: Client,
    revision: u32,
    emit: Emit,
) -> Result<bool, InspectionFailure>
where
    Client: InventoryClient,
    Emit: Copy + AsyncFn(Event),
{
    let mut services = Vec::new();
    att(FailureStage::Services, pin!(client.services(&mut services))).await?;
    for handle in &services {
        let service = handle
            .snapshot()
            .map_err(|reason| InspectionFailure::new(FailureStage::Services, reason))?;
        emit(Event::Item {
            revision,
            item: InspectionItem::Service(service),
        })
        .await;
    }
    emit(Event::Item {
        revision,
        item: InspectionItem::StageComplete(InventoryStage::Services),
    })
    .await;
    let mut plan = Plan {
        rows: Vec::new(),
        readable: Vec::new(),
        reads_complete: true,
    };
    let mut spans = [Span::EMPTY; 24];
    let mut characteristics_complete = true;
    for (record, span) in services.iter().zip(&mut spans) {
        if plan.rows.is_full() {
            characteristics_complete = false;
            break;
        }
        let service = record
            .snapshot()
            .map_err(|reason| InspectionFailure::new(FailureStage::Characteristics, reason))?;
        *span = characteristics(client, revision, service, &mut plan, emit).await?;
        characteristics_complete &= span.complete;
    }
    if characteristics_complete {
        emit(Event::Item {
            revision,
            item: InspectionItem::StageComplete(InventoryStage::Characteristics),
        })
        .await;
    }
    // Service order need not match handle order. Unvisited services retain
    // an empty span with no right boundary for a final descriptor search.
    let mut descriptor_total = 0_usize;
    let mut descriptors_complete = true;
    for (record, span) in services.iter().zip(&spans) {
        let service = record
            .snapshot()
            .map_err(|reason| InspectionFailure::new(FailureStage::Descriptors, reason))?;
        let service_rows = plan
            .rows
            .get(usize::from(span.first)..usize::from(span.end))
            .ok_or_else(|| InspectionFailure::new(FailureStage::Descriptors, FailureReason::InvalidValue))?;
        descriptors_complete &= span.complete;
        for (index, row) in service_rows.iter().enumerate() {
            if let Some((from, to)) = descriptor_range(service, service_rows, index, span.complete) {
                descriptors_complete &= descriptors(
                    client,
                    revision,
                    service.start,
                    row.handle,
                    (from, to),
                    &mut descriptor_total,
                    emit,
                )
                .await?;
            }
        }
    }
    if descriptors_complete {
        emit(Event::Item {
            revision,
            item: InspectionItem::StageComplete(InventoryStage::Descriptors),
        })
        .await;
    }
    let reads_complete = plan.reads_complete && characteristics_complete;
    for &entry in &plan.readable {
        read_value(client, revision, entry, emit).await?;
    }
    if reads_complete {
        emit(Event::Item {
            revision,
            item: InspectionItem::StageComplete(InventoryStage::Reads),
        })
        .await;
    }
    Ok(!(characteristics_complete && descriptors_complete && reads_complete))
}

/// Retained discovery rows and a separately bounded allowlist for later reads.
struct Plan {
    /// Accepted declarations in service order, including valid partial prefixes.
    rows: Vec<Characteristic, 64>,
    /// Service start, short UUID and value handle for each allowed read.
    readable: Vec<(u16, u16, u16), 16>,
    /// False if a permitted value did not fit the read list.
    reads_complete: bool,
}

/// Half-open interval in the 64-row declaration buffer for one service.
#[derive(Clone, Copy)]
struct Span {
    /// First retained index, at most 64 even when the interval is empty.
    first: u8,
    /// Exclusive upper index. Empty intervals require no descriptor queries.
    end: u8,
    /// True only when the client exhausted every declaration in this service.
    complete: bool,
}
impl Span {
    /// No declaration query was issued for this service.
    const EMPTY: Self = Self {
        first: 0,
        end: 0,
        complete: false,
    };
}

/// Queries `service` using `client`, retains rows and read candidates in `plan`
/// and awaits `emit` for each accepted row under `revision`. Returns its row span.
///
/// # Errors
/// Returns stage and range evidence after publishing the valid prefix.
/// An unsupported driver stop, malformed declaration or timeout ends inventory.
async fn characteristics<Client, Emit>(
    client: Client,
    revision: u32,
    service: Service,
    plan: &mut Plan,
    emit: Emit,
) -> Result<Span, InspectionFailure>
where
    Client: InventoryClient,
    Emit: Copy + AsyncFn(Event),
{
    let rows = &mut plan.rows;
    let start = service.start;
    let end = service.end;
    let service_uuid = service.uuid;
    let first_row = rows.len();
    let mut complete = true;
    let mut malformed = None;
    let mut previous_value = start;
    let mut last_accepted = None;
    let started = Instant::now();
    let result = att(
        FailureStage::Characteristics,
        pin!(
            client.read_by_type(start, end, &Uuid::new_short(0x2803), |declaration, bytes| {
                let row = match characteristic_from_wire(start, end, previous_value, declaration, bytes) {
                    Ok(row) => row,
                    Err(reason) => {
                        malformed = Some((reason, RejectedDeclaration::from_wire(declaration, bytes)));
                        return ControlFlow::Break(());
                    }
                };
                if rows.push(row).is_err() {
                    complete = false;
                    return ControlFlow::Break(());
                }
                previous_value = row.handle;
                last_accepted = Some((declaration, row.handle));
                ControlFlow::Continue(())
            })
        ),
    )
    .await;
    let query_elapsed_ms = elapsed_ms(started);

    // Keep valid rows preceding a malformed response or the capacity boundary.
    for &row in rows
        .get(first_row..)
        .ok_or_else(|| InspectionFailure::new(FailureStage::Characteristics, FailureReason::InvalidValue))?
    {
        if may_read(service_uuid, row.uuid, row.properties)
            && let Some(uuid) = row.uuid.short()
            && plan.readable.push((start, uuid, row.handle)).is_err()
        {
            plan.reads_complete = false;
        }
        emit(Event::Item {
            revision,
            item: InspectionItem::Characteristic(row),
        })
        .await;
    }
    // Attach application query context without guessing the hidden ATT page cursor.
    let stopped = result.map_err(|mut failure| {
        failure.range = Some((start, end));
        failure.last_accepted = last_accepted;
        failure
    })?;
    if let Some((reason, rejected)) = malformed {
        let mut failure = InspectionFailure::new(FailureStage::Characteristics, reason);
        failure.range = Some((start, end));
        failure.last_accepted = last_accepted;
        failure.rejected = Some(rejected);
        failure.elapsed_ms = Some(query_elapsed_ms);
        return Err(failure);
    }
    // Trouble returns Some only for a callback break. Malformed declarations
    // were handled above, so only a local capacity stop can explain it.
    if stopped.is_some() == complete {
        let mut failure = InspectionFailure::new(FailureStage::Characteristics, FailureReason::UnexpectedResponse);
        failure.range = Some((start, end));
        failure.last_accepted = last_accepted;
        failure.elapsed_ms = Some(query_elapsed_ms);
        return Err(failure);
    }
    Ok(Span {
        first: u8::try_from(first_row)
            .map_err(|_overflow| InspectionFailure::new(FailureStage::Characteristics, FailureReason::Capacity))?,
        end: u8::try_from(rows.len())
            .map_err(|_overflow| InspectionFailure::new(FailureStage::Characteristics, FailureReason::Capacity))?,
        complete,
    })
}

/// Reads one permitted `entry` using `client` and publishes via `emit` under `revision`.
/// The service start, UUID and value handle identify the read. Time is frozen before publication.
///
/// # Errors
/// Returns terminal read failures with their handle and elapsed milliseconds.
/// Protected and unavailable reads retain their exact ATT evidence and permit continuation.
async fn read_value<Client, Emit>(
    client: Client,
    revision: u32,
    entry: (u16, u16, u16),
    emit: Emit,
) -> Result<(), InspectionFailure>
where
    Client: InventoryClient,
    Emit: Copy + AsyncFn(Event),
{
    let (service_start, uuid, handle) = entry;
    let mut bytes = [0_u8; 64];
    let started = Instant::now();
    let read = async {
        if uuid == 0x2B2A {
            // Core Vol3 PartG7.3 requires ReadUsingCharacteristicUUID.
            let mut length = None;
            let stopped = client
                .read_by_type(1, u16::MAX, &Uuid::new_short(0x2B2A), |found_handle, value| {
                    if found_handle == handle {
                        let count = value.len().min(bytes.len());
                        bytes.split_at_mut(count).0.copy_from_slice(value.split_at(count).0);
                        length = Some(count);
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                })
                .await?;
            match (stopped, length) {
                (Some(()), Some(count)) => Ok(count),
                (None, None) => Err(FailureReason::NotFound),
                _ => Err(FailureReason::UnexpectedResponse),
            }
        } else {
            client.read_handle(handle, &mut bytes).await
        }
    };
    let read_result = with_timeout(Duration::from_secs(3), pin!(read)).await;
    let (result, value, read_failure) = match read_result {
        Err(_) => (ReadResult::Error, Payload::empty(), Some(FailureReason::Timeout)),
        Ok(Ok(length)) => {
            // A faulty adapter must not turn a count into an out-of-range
            // slice or a truncated success. Publish no bytes and end the stage.
            bytes.get(..length).map_or_else(
                || {
                    (
                        ReadResult::Error,
                        Payload::empty(),
                        Some(FailureReason::UnexpectedResponse),
                    )
                },
                |prefix| {
                    let mut value = Payload::new(prefix);
                    value.truncated = length == bytes.len();
                    (ReadResult::Ok, value, None)
                },
            )
        }
        Ok(Err(FailureReason::Att(code))) => {
            (
                device_info_att_result(AttErrorCode::new(code)),
                Payload::empty(),
                Some(FailureReason::Att(code)),
            )
        }
        Ok(Err(error)) => (ReadResult::Error, Payload::empty(), Some(error)),
    };
    // Retain operation time before event-channel backpressure can suspend us.
    let read_elapsed_ms = elapsed_ms(started);
    emit(Event::Item {
        revision,
        item: InspectionItem::Value(InfoValue {
            service_start,
            handle,
            uuid,
            value,
            result,
            failure: read_failure,
            elapsed_ms: read_elapsed_ms,
        }),
    })
    .await;
    if result == ReadResult::Error
        && let Some(reason) = read_failure
    {
        let mut failure = InspectionFailure::new(FailureStage::DeviceInfo, reason);
        failure.range = Some((handle, handle));
        failure.elapsed_ms = Some(read_elapsed_ms);
        return Err(failure);
    }
    Ok(())
}

/// Enumerates inclusive `range` using `client`, publishing through `emit` with
/// `revision`, `service_start` and `characteristic_handle` provenance. Updates the
/// shared `total` (caller invariant: <=128).
///
/// Returns true on range exhaustion or false at the cap. Eight-row batches bound stack use.
/// Terminal handle 0xffff ends normally without wrapping to zero.
///
/// # Errors
/// Returns the original ATT error, invalid descriptor evidence or an
/// inconsistent callback stop. Valid prefix rows have already been published.
async fn descriptors<Client, Emit>(
    client: Client,
    revision: u32,
    service_start: u16,
    characteristic_handle: u16,
    range: (u16, u16),
    total: &mut usize,
    emit: Emit,
) -> Result<bool, InspectionFailure>
where
    Client: InventoryClient,
    Emit: Copy + AsyncFn(Event),
{
    let (mut start, end) = range;
    loop {
        if *total == 128 {
            return Ok(false);
        }
        // Stream small batches; no 128-record temporary on either core's stack.
        let mut batch: Vec<ProbeDescriptor, 8> = Vec::new();
        let mut malformed = false;
        let result = att(
            FailureStage::Descriptors,
            pin!(client.find_information(start, end, |handle, raw_uuid| {
                let Some(uuid) = ProbeUuid::from_wire(raw_uuid.as_raw()) else {
                    malformed = true;
                    return ControlFlow::Break(());
                };
                if batch
                    .push(ProbeDescriptor {
                        service_start,
                        characteristic_handle,
                        handle,
                        uuid,
                    })
                    .is_err()
                {
                    malformed = true;
                    return ControlFlow::Break(());
                }
                if batch.is_full() || total.checked_add(batch.len()) == Some(128) {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })),
        )
        .await;
        let last = batch.last().map(|row| row.handle);
        *total = total
            .checked_add(batch.len())
            .filter(|count| *count <= 128)
            .ok_or_else(|| InspectionFailure::new(FailureStage::Descriptors, FailureReason::InvalidValue))?;
        for &row in &batch {
            emit(Event::Item {
                revision,
                item: InspectionItem::Descriptor(row),
            })
            .await;
        }
        let broke = result
            .map_err(|mut failure| {
                failure.range = Some((start, end));
                failure
            })?
            .is_some();
        if malformed {
            return Err(InspectionFailure::new(
                FailureStage::Descriptors,
                FailureReason::InvalidValue,
            ));
        }
        // The driver must acknowledge the callback's actual stop, even if the
        // final descriptor happens to coincide with the range end. Otherwise
        // a partial page could authorize the next stage or repeat the walk.
        if broke != (batch.is_full() || *total == 128) {
            let mut failure = InspectionFailure::new(FailureStage::Descriptors, FailureReason::UnexpectedResponse);
            failure.range = Some((start, end));
            return Err(failure);
        }
        if !broke || last == Some(end) {
            return Ok(true);
        }
        start = last
            .and_then(|handle| handle.checked_add(1))
            .ok_or_else(|| InspectionFailure::new(FailureStage::Descriptors, FailureReason::InvalidValue))?;
    }
}
