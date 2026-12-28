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
//! Actual cross-core event forwarding: lazy ownership, FIFO backpressure and cancellation.
#[path = "../../firmware/ble-probe/src/event_delivery.rs"]
pub mod bridge;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Poll the actual bounded event channel without controller or executor tasks.
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use dashboard_core::discovery::Event;

    use super::bridge;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns distinguishable terminal evidence for `revision`; no live cleanup is implied.
    fn event(revision: u32) -> Event {
        Event::InspectionEnd {
            revision,
            at_ms: u64::from(revision),
            cleanup_complete: false,
            disconnect_reason: Some(0x16),
        }
    }

    /// Drains one event and verifies all fields against `revision`, including the valid false state.
    ///
    /// # Errors
    /// Returns an error for an empty queue, wrong variant or mismatch in the retained inspection fields.
    fn receive(revision: u32) -> Result<(), String> {
        let Event::InspectionEnd {
            revision: actual,
            at_ms,
            cleanup_complete,
            disconnect_reason,
        } = bridge::EVENTS.try_receive().checked()?
        else {
            return Err("unexpected event variant".into());
        };
        check_eq!(actual, revision);
        check_eq!(at_ms, u64::from(revision));
        check!(!cleanup_complete);
        check_eq!(disconnect_reason, Some(0x16));
        Ok(())
    }

    /// Creation is lazy; full queues preserve order, and cancellation cannot publish a pending event later.
    ///
    /// # Errors
    /// Returns an error for reordering, premature publication, lost backpressure or a leaked cancellation.
    #[test]
    fn forwarding_preserves_lazy_send_fifo_and_cancellation() -> Result<(), String> {
        let mut cx = Context::from_waker(Waker::noop());
        let unpolled = bridge::emit_event(event(99));
        check!(bridge::EVENTS.try_receive().is_err());
        drop(unpolled);
        for revision in 1..=8 {
            let mut send = pin!(bridge::emit_event(event(revision)));
            check_eq!(send.as_mut().poll(&mut cx), Poll::Ready(()));
        }
        {
            let mut canceled = pin!(bridge::emit_event(event(100)));
            check!(canceled.as_mut().poll(&mut cx).is_pending());
        }
        let mut delayed = pin!(bridge::emit_event(event(9)));
        check!(delayed.as_mut().poll(&mut cx).is_pending());
        receive(1)?;
        check_eq!(delayed.as_mut().poll(&mut cx), Poll::Ready(()));
        for revision in 2..=9 {
            receive(revision)?;
        }
        check!(bridge::EVENTS.try_receive().is_err());
        let mut next = pin!(bridge::emit_event(event(10)));
        check_eq!(next.as_mut().poll(&mut cx), Poll::Ready(()));
        receive(10)?;
        Ok(())
    }
}
