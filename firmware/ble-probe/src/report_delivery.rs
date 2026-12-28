//! Lossy advertisements with an atomic saturation counter and status latch.
use core::sync::atomic::{AtomicU32, Ordering};

use dashboard_core::discovery::Event;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

/// Lossy bounded advertisement events; full queue increments a saturating drop counter.
pub(crate) static REPORTS: Channel<CriticalSectionRawMutex, Event, 32> = Channel::new();

/// Saturating advertisement queue-overflow total.
pub(crate) static DROPPED_REPORTS: AtomicU32 = AtomicU32::new(0);
/// Atomic fault-priority latch and live/saved status adapter.
pub(crate) static STATUS: crate::status::Status = crate::status::Status::new();

/// Attempts to queue owned advertisement `event` immediately. Full capacity
/// latches a capacity fault and saturating drop count; no blocking or retry.
pub(crate) fn emit_report(event: Event) {
    if REPORTS.try_send(event).is_err() {
        STATUS.record(crate::status::Fault::Capacity);
        let _ = DROPPED_REPORTS.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_add(1)));
    }
}
