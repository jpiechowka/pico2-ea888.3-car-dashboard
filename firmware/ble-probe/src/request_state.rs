//! Generation-bound intent and cancellation for the selected operation.
use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

use dashboard_core::discovery::{Action, Request};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

#[path = "../../pico2/src/tasks/intent.rs"]
pub mod intent;

/// Only the active connect/inspect or post-cleanup waiter listens at one time.
static CHANGED: intent::Notice = intent::Notice::new();
/// Latest UI-issued operation generation, copied under a short cross-core lock.
static REQUEST: Mutex<CriticalSectionRawMutex, Cell<Request>> = Mutex::new(Cell::new(Request::INITIAL));
/// Explicit stop for one nonzero collector generation, retained without replacing its request.
/// Generations never wrap; a later request cannot inherit this stop marker.
static COLLECTION_CANCELLED: AtomicU32 = AtomicU32::new(0);

/// Returns the latest operation request as one coherent generation/payload copy.
pub(crate) fn request() -> Request { REQUEST.lock(|cell| cell.get()) }
/// Replaces the operation with `request`; radio observes generation changes to
/// cancel old work before admitting another operation.
pub(crate) fn set_request(request: Request) {
    REQUEST.lock(|cell| cell.set(request));
    CHANGED.notify();
}

/// Wait for a replacement `revision`. Active identity work sets `include_stop`
/// to also honor same-revision cancellation.
///
/// After cleanup only replacement can start new work, even with a latched stop.
pub(crate) async fn wait(
    revision: u32,
    include_stop: bool,
) {
    CHANGED
        .wait(|| request().revision != revision || (include_stop && collection_cancelled(revision)))
        .await;
}

/// Requests collection stop for the current nonzero `revision`, preserving its action/evidence.
///
/// Foreign generations and ordinary Inspect/Scan are ignored. Repeated calls are idempotent;
/// this is cancellation intent, never an acknowledgment of channel/link cleanup.
pub(crate) fn cancel_collection(revision: u32) {
    let current = request();
    if revision != 0
        && current.revision == revision
        && matches!(current.action, Action::Collect(_))
        && !collection_cancelled(revision)
    {
        COLLECTION_CANCELLED.store(revision, Ordering::Release);
        CHANGED.notify();
    }
}
/// Returns whether explicit cancellation targets nonzero `revision`; no request is changed.
/// Retaining the marker through End prevents reconnection under the same generation.
pub(crate) fn collection_cancelled(revision: u32) -> bool {
    revision != 0 && COLLECTION_CANCELLED.load(Ordering::Acquire) == revision
}
