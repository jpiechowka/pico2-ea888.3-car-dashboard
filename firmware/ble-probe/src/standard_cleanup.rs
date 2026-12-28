//! End-of-inventory publication after the standard probe disconnects.
/// Sample local/terminal evidence after cleanup, even when inventory succeeded.
/// Return acknowledgment only; the model separately classifies termination quality.
/// Awaits `wait`, samples `now_ms` and `context` afterward, and uses `emit` to
/// publish context before the end event under `revision`. Returns the wait's bool,
/// including false on incomplete cleanup; event publication is awaited reliably.
/// Do not cancel between messages if the model must receive a terminal end event.
pub(crate) async fn finish_cleanup(
    revision: u32,
    wait: impl Future<Output = bool>,
    now_ms: impl FnOnce() -> u64,
    context: impl FnOnce() -> Option<dashboard_core::discovery::ConnectionFailureContext>,
    emit: impl AsyncFn(dashboard_core::discovery::Event),
) -> bool {
    let complete = wait.await;
    let at_ms = now_ms();
    let context = context();
    if let Some(context) = context {
        emit(dashboard_core::discovery::Event::FailureContext { revision, context }).await;
    }
    emit(dashboard_core::discovery::Event::InspectionEnd {
        revision,
        at_ms,
        cleanup_complete: complete,
        disconnect_reason: context.and_then(|context| context.disconnect_reason),
    })
    .await;
    complete
}
