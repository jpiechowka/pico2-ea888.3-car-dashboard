//! Single radio-task waiter for changes to independently owned operation state.
//! Unrelated PIO and DMA wakes can repoll this future through the joined runner.

use core::future::poll_fn;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::Poll;

use embassy_sync::waitqueue::AtomicWaker;

/// Coalesces wake hints. Only an authoritative revision or cancellation check
/// may end a wait. The notifier neither owns a ticket nor acknowledges cleanup.
pub(crate) struct Notice {
    /// False after the sole waiter claims all currently published hints.
    pending: AtomicBool,
    /// Sole active radio operation. Consecutive waits may replace its registration.
    waker: AtomicWaker,
}

impl Notice {
    /// Return an idle notice with no registered waiter or pending change.
    pub(crate) const fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            waker: AtomicWaker::new(),
        }
    }

    /// Hint after publishing a new revision or cancellation. A waiter starting
    /// after this call always rechecks the authoritative state on its first poll.
    pub(crate) fn notify(&self) {
        self.pending.store(true, Ordering::Release);
        self.waker.wake();
    }

    /// Wait until `changed` confirms invalidation, checking once on entry and
    /// again after hints. The caller must serialize waits on this notice.
    ///
    /// Register before checking so a concurrent publication schedules another
    /// poll. Claim hints before reading state so changes during that read remain
    /// pending. Cancellation leaves no operation authority in the registration.
    pub(crate) async fn wait<F>(
        &self,
        mut changed: F,
    ) where
        F: FnMut() -> bool + Send,
    {
        let mut first = true;
        poll_fn(|cx| {
            self.waker.register(cx.waker());
            if !first && !self.pending.load(Ordering::Acquire) {
                return Poll::Pending;
            }
            first = false;
            let _coalesced = self.pending.swap(false, Ordering::AcqRel);
            if changed() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
    }
}
