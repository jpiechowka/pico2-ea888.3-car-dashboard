//! Manual standard GATT inspection. This owner is absent from both NGM binaries.
use core::cell::Cell;
use core::pin::pin;

use dashboard_core::discovery::{
    Event,
    FailureReason,
    FailureStage,
    InspectionFailure,
    Peer,
    ProbeError,
    RadioPhase,
    Request,
};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use trouble_host::prelude::*;

use crate::bridge;
use crate::errors::failure_reason;
use crate::radio::{
    HOST_COMMANDS,
    SERVICE_LIMIT,
    att,
    changed,
    connection_context,
    connection_events,
    elapsed_ms,
    failed,
    fault,
    link_info,
    selected_address,
    selected_config,
    state,
};

/// Waits up to five seconds for `stack` connections to become idle, publishes
/// terminal evidence for `revision` from optional `connection`, then clears
/// `active_inspection`. A missed acknowledgement enters nonreturning fatal state;
/// queued disconnect alone is not completion and cleanup never starts another peer.
async fn cleanup(
    stack: &Stack<'_, ExternalController<cyw43::bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    revision: u32,
    connection: Option<&Connection<'_, DefaultPacketPool>>,
    active_inspection: &Cell<Option<u32>>,
) {
    state(revision, RadioPhase::Disconnecting, ProbeError::None).await;
    let complete = crate::standard_cleanup::finish_cleanup(
        revision,
        async {
            with_timeout(Duration::from_secs(5), async {
                while !stack.connections_idle() {
                    Timer::after_millis(10).await;
                }
            })
            .await
            .is_ok()
        },
        || Instant::now().as_millis(),
        || connection.map(connection_context),
        bridge::emit_event,
    )
    .await;
    active_inspection.set(None);
    if !complete {
        fault(ProbeError::Cleanup).await;
    }
}

/// Publishes retained local/controller termination evidence from `connection`
/// under `revision` before cleanup, preserving it even if later cleanup stalls.
async fn failure_context(
    connection: &Connection<'_, DefaultPacketPool>,
    revision: u32,
) {
    bridge::emit_event(Event::FailureContext {
        revision,
        context: connection_context(connection),
    })
    .await;
}

/// Connects `central` only to selected `peer` for `request` on `stack`, with
/// `active_inspection` retained until acknowledged cleanup. Eight-second connect
/// and 30-second inventory bounds race generation change; losing futures drop
/// before cleanup. Rejects peer mismatch and always disconnects after inventory.
/// Valid partial results remain evidence; completion does not imply proprietary access.
/// Only the standard binary aliases this entrypoint, even with identity features.
pub(crate) async fn inspect_peer(
    stack: &Stack<'_, ExternalController<cyw43::bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    central: &mut Central<
        '_,
        ExternalController<cyw43::bluetooth::BtDriver<'static>, HOST_COMMANDS>,
        DefaultPacketPool,
    >,
    request: Request,
    peer: Peer,
    active_inspection: &Cell<Option<u32>>,
) {
    let peers = [selected_address(peer)];
    let config = selected_config(&peers);
    state(request.revision, RadioPhase::Connecting, ProbeError::None).await;
    let connect_started = Instant::now();
    let connected = {
        let connect = pin!(central.connect(&config));
        select(changed(request.revision), with_timeout(Duration::from_secs(8), connect)).await
    };
    // The pinned connect operation has been dropped before cleanup can wait.
    let connection = match connected {
        Either::First(()) => {
            defmt::info!("probe.radio stage=connect-canceled revision={}", request.revision);
            cleanup(stack, request.revision, None, active_inspection).await;
            return;
        }
        Either::Second(Err(_)) => {
            let mut failure = InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout);
            failure.elapsed_ms = Some(elapsed_ms(connect_started));
            failed(request.revision, failure).await;
            cleanup(stack, request.revision, None, active_inspection).await;
            state(request.revision, RadioPhase::Paused, ProbeError::Timeout).await;
            return;
        }
        Either::Second(Ok(Err(error))) => {
            let mut failure = InspectionFailure::new(FailureStage::Connect, failure_reason(error));
            failure.elapsed_ms = Some(elapsed_ms(connect_started));
            failed(request.revision, failure).await;
            cleanup(stack, request.revision, None, active_inspection).await;
            state(request.revision, RadioPhase::Paused, ProbeError::Connect).await;
            return;
        }
        Either::Second(Ok(Ok(connection))) => connection,
    };
    // Freeze link timing before any bounded event-channel publication can wait.
    let connected_at_ms = Instant::now().as_millis();
    let connect_elapsed_ms = elapsed_ms(connect_started);
    if connection.peer_address() != peers[0] {
        connection.disconnect();
        failed(
            request.revision,
            InspectionFailure::new(FailureStage::Connect, FailureReason::PeerMismatch),
        )
        .await;
        cleanup(stack, request.revision, Some(&connection), active_inspection).await;
        state(request.revision, RadioPhase::Paused, ProbeError::InvalidPeer).await;
        return;
    }
    state(request.revision, RadioPhase::Discovering, ProbeError::None).await;
    link_info(
        &connection,
        request.revision,
        connected_at_ms,
        connect_elapsed_ms,
        false,
    )
    .await;
    let inspection_started = Instant::now();
    let mtu_ready = Cell::new(false);
    let result = {
        let work = pin!(inspect(
            stack,
            &connection,
            request.revision,
            connected_at_ms,
            connect_elapsed_ms,
            &mtu_ready,
        ));
        select(changed(request.revision), with_timeout(Duration::from_secs(30), work)).await
    };
    // Client/request futures are gone. Late ATT responses cannot become a new request.
    connection.disconnect();
    // Final observed parameters, including updates delivered during inventory.
    // This is a local snapshot, not another controller or ATT request.
    link_info(
        &connection,
        request.revision,
        connected_at_ms,
        connect_elapsed_ms,
        mtu_ready.get(),
    )
    .await;
    match &result {
        Either::Second(Err(_)) => {
            let mut failure = InspectionFailure::new(FailureStage::Inspection, FailureReason::Timeout);
            failure.elapsed_ms = Some(elapsed_ms(inspection_started));
            failed(request.revision, failure).await;
        }
        Either::Second(Ok(Err(failure))) => failed(request.revision, *failure).await,
        _ => {}
    }
    let has_failure = matches!(&result, Either::Second(Err(_)) | Either::Second(Ok(Err(_))));
    if has_failure {
        // Retain local ingress evidence even if terminal cleanup later stalls.
        failure_context(&connection, request.revision).await;
    }
    cleanup(stack, request.revision, Some(&connection), active_inspection).await;

    // Cleanup publishes late ingress and HCI reason even after successful work.
    match result {
        Either::First(()) => {
            defmt::info!("probe.radio stage=inspect-canceled revision={}", request.revision);
        }
        Either::Second(Err(_)) => state(request.revision, RadioPhase::Paused, ProbeError::Timeout).await,
        Either::Second(Ok(Err(failure))) => state(request.revision, RadioPhase::Paused, failure.error()).await,
        Either::Second(Ok(Ok(limited))) => {
            bridge::emit_event(Event::Complete {
                revision: request.revision,
                limited,
            })
            .await;
            state(
                request.revision,
                RadioPhase::Paused,
                if limited {
                    ProbeError::Capacity
                } else {
                    ProbeError::None
                },
            )
            .await;
        }
    }
}

/// Starts a GATT client on `stack`/`connection` while connection events remain
/// polled, then enumerates under `revision`. `connected_at_ms`/`connect_elapsed_ms`
/// retain pre-publication timing; `mtu_ready` latches only after client startup.
/// Returns capacity-limited flag or stage failure; drops losing work before the
/// caller requests disconnect. No pairing or proprietary values are requested.
async fn inspect(
    stack: &Stack<'_, ExternalController<cyw43::bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
    revision: u32,
    connected_at_ms: u64,
    connect_elapsed_ms: u32,
    mtu_ready: &Cell<bool>,
) -> Result<bool, InspectionFailure> {
    let mut client_slot = None;
    crate::session::inspect_with_events(
        pin!(att(
            FailureStage::Mtu,
            pin!(GattClient::<_, _, SERVICE_LIMIT>::new_into(
                stack,
                connection,
                &mut client_slot
            ))
        )),
        async |client| {
            let client = *client;
            mtu_ready.set(true);
            link_info(connection, revision, connected_at_ms, connect_elapsed_ms, true).await;
            let outcome = {
                let work = pin!(crate::inventory::inventory(client, revision, &bridge::emit_event));
                let task = pin!(client.task());
                select(work, task).await
            };
            match outcome {
                Either::First(result) => result,
                Either::Second(result) => {
                    Err(InspectionFailure::new(
                        FailureStage::ClientTask,
                        result.err().map(failure_reason).unwrap_or(FailureReason::Disconnected),
                    ))
                }
            }
        },
        pin!(connection_events(stack, connection)),
    )
    .await
}
