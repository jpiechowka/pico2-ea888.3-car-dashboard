#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Cooperative USB session fencing prevents old I/O from consuming a new host's traffic.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[path = "../../firmware/ble-probe/src/usb_session.rs"]
pub mod usb_session;
#[cfg(test)]
mod tests {
    //! Exercise pending endpoint operations, stale tokens and reset wakeups without USB traffic.
    use core::cell::{Cell, RefCell};
    use core::future::{poll_fn, ready};
    use core::pin::pin;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};
    extern crate alloc;
    use self::alloc::sync::Arc;
    use self::alloc::task::Wake;
    use super::checks::{Checked as _, check, check_eq};
    use super::usb_session::{Changed, Session};

    /// Reconfiguration rejects a pending old read before it can consume the new host's first packet.
    ///
    /// # Errors
    /// Returns an error for stale endpoint polling, a consumed command byte or a lost new session.
    #[test]
    fn reset_while_read_pending_preserves_the_next_hosts_first_packet() -> Result<(), String> {
        let session = Session::new();
        session.change(true);
        let old_epoch = session.current().checked()?;
        let packet = RefCell::new(None);
        let polls = Cell::new(0_usize);
        let read = poll_fn(|_| {
            polls.set(polls.get().strict_add(1));
            packet.borrow_mut().take().map_or(Poll::Pending, Poll::Ready)
        });
        let mut old = pin!(session.guard(old_epoch, read));
        let mut cx = Context::from_waker(Waker::noop());
        check_eq!(old.as_mut().poll(&mut cx), Poll::Pending);
        session.change(false);
        session.change(true);
        *packet.borrow_mut() = Some(b'N');
        check_eq!(old.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
        check_eq!(polls.get(), 1, "old read must not consume the new host's command");
        let mut new = pin!(session.guard(
            session.current().checked()?,
            poll_fn(|_| packet.borrow_mut().take().map_or(Poll::Pending, Poll::Ready))
        ));
        check_eq!(new.as_mut().poll(&mut cx), Poll::Ready(Ok(b'N')));
        Ok(())
    }
    /// A newly writable endpoint cannot cause a stale session's pending write to enqueue bytes.
    ///
    /// # Errors
    /// Returns an error for a stale write, ignored generation change or missing endpoint suspension.
    #[test]
    fn pending_old_write_never_enqueues_after_reconfiguration() -> Result<(), String> {
        let session = Session::new();
        session.change(true);
        let epoch = session.current().checked()?;
        let writable = Cell::new(false);
        let queued = RefCell::new(Vec::new());
        let write = poll_fn(|_| {
            if writable.get() {
                queued.borrow_mut().push(b'O');
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        });
        let mut old = pin!(session.guard(epoch, write));
        let mut cx = Context::from_waker(Waker::noop());
        check_eq!(old.as_mut().poll(&mut cx), Poll::Pending);
        session.change(false);
        session.change(true);
        writable.set(true);
        check_eq!(old.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
        check!(queued.borrow().is_empty(), "no old byte may reach newly enabled DPRAM");
        Ok(())
    }
    /// Thread-safe count of explicit wake notifications.
    struct Counter(
        /// Sequentially consistent wake count, initially zero.
        AtomicUsize,
    );
    impl Wake for Counter {
        /// Consumes this `self` reference and records one wake notification.
        ///
        /// # Panics
        /// Detects overflow before a wrapped count could hide a wake.
        fn wake(self: Arc<Self>) {
            assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), usize::MAX, "wake count wrapped");
        }

        /// Borrows `self` and records one wake without consuming the caller's reference.
        ///
        /// # Panics
        /// Detects overflow before a wrapped count could hide a wake.
        fn wake_by_ref(self: &Arc<Self>) {
            assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), usize::MAX, "wake count wrapped");
        }
    }
    /// Deconfiguration wakes a stalled guard and rejects it without polling the endpoint again.
    ///
    /// # Errors
    /// Returns an error for missed wakeup, extra endpoint polls or stale generation retention.
    #[test]
    fn configuration_false_wakes_a_pending_guard_without_endpoint_progress() -> Result<(), String> {
        let session = Session::new();
        check!(session.current().is_none());
        session.change(true);
        let epoch = session.current().checked()?;
        let count = Arc::new(Counter(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let polls = Cell::new(0_usize);
        let mut guarded = pin!(session.guard(
            epoch,
            poll_fn(|_| {
                polls.set(polls.get().strict_add(1));
                Poll::<()>::Pending
            })
        ));
        check_eq!(guarded.as_mut().poll(&mut cx), Poll::Pending);
        session.change(false);
        check!(session.current().is_none());
        check_eq!(count.0.load(Ordering::SeqCst), 1);
        check_eq!(guarded.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
        check_eq!(polls.get(), 1);
        Ok(())
    }
    /// Stale generations never poll; current endpoint errors remain nested inside successful guarding.
    ///
    /// # Errors
    /// Returns an error for a stale endpoint poll or loss of the current endpoint error.
    #[test]
    fn stale_tokens_never_poll_even_immediately_ready_io_and_current_error_is_preserved() -> Result<(), String> {
        let session = Session::new();
        session.change(true);
        let old = session.current().checked()?;
        session.change(true);
        let polled = Cell::new(false);
        let mut stale = pin!(session.guard(
            old,
            poll_fn(|_| {
                polled.set(true);
                Poll::Ready(())
            })
        ));
        let mut cx = Context::from_waker(Waker::noop());
        check_eq!(stale.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
        check!(!polled.get(), "stale operation polled");
        let mut current = pin!(session.guard(session.current().checked()?, ready(Err::<(), _>("endpoint error"))));
        check_eq!(current.as_mut().poll(&mut cx), Poll::Ready(Ok(Err("endpoint error"))));
        Ok(())
    }
    /// A pending generation-change future resolves when configuration is cleared.
    ///
    /// # Errors
    /// Returns an error for a missing session or incorrect pending and ready states.
    #[test]
    fn session_change_wait_is_woken_and_resolves_for_reset() -> Result<(), String> {
        let session = Session::new();
        session.change(true);
        let epoch = session.current().checked()?;
        let mut changed = pin!(session.changed(epoch));
        let mut cx = Context::from_waker(Waker::noop());
        check_eq!(changed.as_mut().poll(&mut cx), Poll::Pending);
        session.change(false);
        check_eq!(changed.as_mut().poll(&mut cx), Poll::Ready(()));
        Ok(())
    }
}
