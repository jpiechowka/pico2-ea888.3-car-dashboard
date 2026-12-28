//! Queue-backed lossless radio events. Senders retain each event until accepted.
use dashboard_core::discovery::Event;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

/// Reliable inventory/cleanup events; senders await capacity instead of dropping evidence.
pub(crate) static EVENTS: Channel<CriticalSectionRawMutex, Event, 8> = Channel::new();

/// Returns a lazy send future owning `event`, without a second async relay.
/// Polling awaits capacity; completion means queued, not yet consumed. Dropping
/// before completion discards this event, so required terminal publications retain it.
/// One shared poll boundary avoids duplicating the queue state machine at each publisher.
pub(crate) fn emit_event(event: Event) -> impl Future<Output = ()> {
    let mut send = EVENTS.send(event);
    core::future::poll_fn(move |cx| poll_event_send(&mut send, cx))
}

/// Polls the original queue `send` with `cx`, preserving its acceptance and wakeup result.
/// Locked Embassy SendFuture is Unpin and retains the event while full; no extra event
/// owner, queue, allocation or cancellation action is introduced by this boundary.
/// Returns Pending while capacity is unavailable or Ready after the event is queued.
/// As with the original future, polling again after Ready panics.
#[inline(never)]
fn poll_event_send(
    send: &mut embassy_sync::channel::SendFuture<'_, CriticalSectionRawMutex, Event, 8>,
    cx: &mut core::task::Context<'_>,
) -> core::task::Poll<()> {
    Future::poll(core::pin::Pin::new(send), cx)
}
