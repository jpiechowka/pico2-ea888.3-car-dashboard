//! End-of-inventory publication after the standard probe disconnects.
use dashboard_core::discovery::{ConnectionFailureContext, Event};

/// Sample local/terminal evidence after cleanup, even when inventory succeeded.
/// Return acknowledgment only; the model separately classifies termination quality.
///
/// Awaits `wait`, samples `now_ms` and `context` afterward, and uses `emit` to
/// publish context before the end event under `revision`. Returns the wait's bool,
/// including false on incomplete cleanup; event publication is awaited reliably.
/// Do not cancel between messages if the model must receive a terminal end event.
pub(super) async fn finish_cleanup(
    revision: u32,
    wait: impl Future<Output = bool>,
    now_ms: impl FnOnce() -> u64,
    context: impl FnOnce() -> Option<ConnectionFailureContext>,
    emit: impl AsyncFn(Event),
) -> bool {
    let complete = wait.await;
    let at_ms = now_ms();
    let evidence = context();
    if let Some(observation) = evidence {
        emit(Event::FailureContext {
            revision,
            context: observation,
        })
        .await;
    }
    emit(Event::InspectionEnd {
        revision,
        at_ms,
        cleanup_complete: complete,
        disconnect_reason: evidence.and_then(|observation| observation.disconnect_reason),
    })
    .await;
    complete
}
