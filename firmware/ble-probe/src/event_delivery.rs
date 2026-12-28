//! Queue-backed lossless radio events. Senders retain each event until accepted.
use dashboard_core::discovery::Event;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

/// Reliable inventory/cleanup events; senders await capacity instead of dropping evidence.
pub(crate) static EVENTS: Channel<CriticalSectionRawMutex, Event, 8> = Channel::new();

/// Returns a lazy send future owning `event`, without a second async relay.
///
/// Polling awaits capacity; completion means queued, not yet consumed. Dropping
/// before completion discards this event, so required terminal publications retain it.
pub(crate) fn emit_event(event: Event) -> impl Future<Output = ()> { EVENTS.send(event) }
