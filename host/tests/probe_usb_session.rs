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

/// Production generation guard, including its internal exhaustion regression.
#[path = "../../firmware/ble-probe/src/usb_session.rs"]
mod usb_session;
use core::future::{poll_fn, ready};
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

use usb_session::{Changed, Session};

/// Reconfiguration rejects a pending old read before it can consume the new host's first packet.
#[test]
fn reset_while_read_pending_preserves_the_next_hosts_first_packet() {
    let session = Session::new();
    session.change(true);
    let old_epoch = session.current().unwrap();
    let packet = RefCell::new(None);
    let polls = Cell::new(0);
    let read = poll_fn(|_| {
        polls.set(polls.get() + 1);
        packet.borrow_mut().take().map_or(Poll::Pending, Poll::Ready)
    });
    let mut old = pin!(session.guard(old_epoch, read));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(old.as_mut().poll(&mut cx), Poll::Pending);
    session.change(false);
    session.change(true);
    *packet.borrow_mut() = Some(b'N');
    assert_eq!(old.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
    assert_eq!(polls.get(), 1, "old read must not consume the new host's command");
    let mut new = pin!(session.guard(
        session.current().unwrap(),
        poll_fn(|_| packet.borrow_mut().take().map_or(Poll::Pending, Poll::Ready))
    ));
    assert_eq!(new.as_mut().poll(&mut cx), Poll::Ready(Ok(b'N')));
}
/// A newly writable endpoint cannot cause a stale session's pending write to enqueue bytes.
#[test]
fn pending_old_write_never_enqueues_after_reconfiguration() {
    let session = Session::new();
    session.change(true);
    let epoch = session.current().unwrap();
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
    assert_eq!(old.as_mut().poll(&mut cx), Poll::Pending);
    session.change(false);
    session.change(true);
    writable.set(true);
    assert_eq!(old.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
    assert!(queued.borrow().is_empty(), "no old byte may reach newly enabled DPRAM");
}
/// Thread-safe count of explicit wake notifications.
struct Counter(
    /// Sequentially consistent wake count, initially zero.
    AtomicUsize,
);
impl Wake for Counter {
    /// Consumes this `self` reference and records one wake notification.
    fn wake(self: Arc<Self>) {
        assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), usize::MAX, "wake count wrapped");
    }

    /// Borrows `self` and records one wake without consuming the caller's reference.
    fn wake_by_ref(self: &Arc<Self>) {
        assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), usize::MAX, "wake count wrapped");
    }
}
/// Deconfiguration wakes a stalled guard and rejects it without polling the endpoint again.
#[test]
fn configuration_false_wakes_a_pending_guard_without_endpoint_progress() {
    let session = Session::new();
    assert!(session.current().is_none());
    session.change(true);
    let epoch = session.current().unwrap();
    let count = Arc::new(Counter(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let polls = Cell::new(0);
    let mut guarded = pin!(session.guard(
        epoch,
        poll_fn(|_| {
            polls.set(polls.get() + 1);
            Poll::<()>::Pending
        })
    ));
    assert_eq!(guarded.as_mut().poll(&mut cx), Poll::Pending);
    session.change(false);
    assert!(session.current().is_none());
    assert_eq!(count.0.load(Ordering::SeqCst), 1);
    assert_eq!(guarded.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
    assert_eq!(polls.get(), 1);
}
/// Stale generations never poll; current endpoint errors remain nested inside successful guarding.
#[test]
fn stale_tokens_never_poll_even_immediately_ready_io_and_current_error_is_preserved() {
    let session = Session::new();
    session.change(true);
    let old = session.current().unwrap();
    session.change(true);
    let mut stale = pin!(session.guard(old, poll_fn(|_| -> Poll<()> { panic!("stale operation polled") })));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(stale.as_mut().poll(&mut cx), Poll::Ready(Err(Changed)));
    let mut current = pin!(session.guard(session.current().unwrap(), ready(Err::<(), _>("endpoint error"))));
    assert_eq!(current.as_mut().poll(&mut cx), Poll::Ready(Ok(Err("endpoint error"))));
}
/// A pending generation-change future resolves when configuration is cleared.
#[test]
fn session_change_wait_is_woken_and_resolves_for_reset() {
    let session = Session::new();
    session.change(true);
    let epoch = session.current().unwrap();
    let mut changed = pin!(session.changed(epoch));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(changed.as_mut().poll(&mut cx), Poll::Pending);
    session.change(false);
    assert_eq!(changed.as_mut().poll(&mut cx), Poll::Ready(()));
}
