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
//! Exercise the actual firmware reply handoff, including hidden late completion.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[path = "../../firmware/ble-probe/src/capture_reply.rs"]
pub mod mailbox;
#[cfg(test)]
mod tests {
    //! Poll the production mailbox with static test envelopes and no hardware or device traffic.
    use core::array::from_fn;
    use core::pin::pin;
    use core::ptr::from_mut;
    use core::task::{Context, Poll, Waker};

    use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    use dashboard_core::discovery::capture_ui as ui;

    use super::checks::{Checked as _, check, check_eq};
    use super::mailbox;

    /// Checks that `channel` neither calls a consumer nor acknowledges a second response.
    ///
    /// # Errors
    /// Returns an error for the duplicate request identity or a spurious successful consumption.
    fn no_replay(channel: &mailbox::Mailbox) -> Result<(), String> {
        let mut duplicate = None;
        let consumed = channel.consume(|received| duplicate = Some(received.id));
        check_eq!(duplicate, None);
        check!(!consumed);
        Ok(())
    }
    /// Publication remains pending until consumption returns the same mutable envelope with consumer updates intact.
    ///
    /// # Errors
    /// Reports premature reuse, altered rows, duplicate consumption or loss of the returned envelope.
    #[test]
    fn reply_is_borrowed_until_consumed_and_the_same_record_returns_to_its_owner() -> Result<(), String> {
        let channel = mailbox::Mailbox::new();
        let reply = Box::leak(Box::new(mailbox::Reply::new()));
        let address = from_mut(reply);
        reply.id = 9;
        reply.completion = ui::Completion::listed([ui::Slot::Saved { generation: 7 }; 4], [None; 4]);
        let mut send = pin!(channel.publish(reply));
        let mut cx = Context::from_waker(Waker::noop());
        check!(send.as_mut().poll(&mut cx).is_pending());
        // Merely enqueueing a reply cannot let the storage owner reuse it.
        check!(send.as_mut().poll(&mut cx).is_pending());
        let mut observation = None;
        check!(channel.consume(|received| {
            let slots = from_fn::<_, 4, _>(|index| received.completion.listing_mut(index).copied());
            observation = Some((
                from_mut(received),
                received.id,
                slots,
                received.completion.listing_mut(4).is_none(),
            ));
            received.length = 123;
        }));
        let (observed, id, slots, bounded) = observation.checked()?;
        check_eq!(observed, address);
        check_eq!(id, 9);
        check_eq!(slots, [Some((ui::Slot::Saved { generation: 7 }, None)); 4]);
        check!(bounded);
        no_replay(&channel)?;
        let Poll::Ready(returned) = send.as_mut().poll(&mut cx) else {
            return Err("reply not returned".into());
        };
        check_eq!(from_mut(returned), address);
        check_eq!(returned.length, 123);
        Ok(())
    }

    /// Failed/stale completions return the identical byte lease after Back, recovery or timeout without replacing
    /// hidden screens.
    ///
    /// # Errors
    /// Reports incorrect request acceptance, lost bytes or a changed screen after the late response.
    #[test]
    fn failed_or_stale_reply_returns_byte_lease_after_back_recovery_and_timeout() -> Result<(), String> {
        for hide in [ui::Input::Back, ui::Input::Recover, ui::Input::Click] {
            for stale in [false, true] {
                let channel = mailbox::Mailbox::new();
                let reply = Box::leak(Box::new(mailbox::Reply::new()));
                let bytes = Box::leak(Box::new([0xA5; PAYLOAD_MAX]));
                let address = from_mut(bytes);
                let mut captures = ui::CaptureUi::new();
                let context = ui::Context {
                    save: ui::SaveAvailability::NoPeer,
                    revision: 1,
                };
                let Some(ui::Action::Refresh { id }) = captures.input(ui::Input::XHold, 1, context) else {
                    return Err("refresh missing".into());
                };
                if hide == ui::Input::Click {
                    check!(captures.tick(1 + ui::OPERATION_TIMEOUT_MS).is_none());
                } else {
                    check_eq!(
                        captures.input(hide, 2, context),
                        (hide == ui::Input::Recover).then_some(ui::Action::Recover)
                    );
                }
                let screen = captures.screen();
                reply.id = if stale { id.checked_add(1).checked()? } else { id };
                reply.completion = ui::Completion::failed(ui::UiError::Storage);
                reply.buffer = Some(bytes);
                let mut send = pin!(channel.publish(reply));
                let mut cx = Context::from_waker(Waker::noop());
                check!(send.as_mut().poll(&mut cx).is_pending());
                let mut lease = None;
                let mut accepted = None;
                check!(channel.consume(|received| {
                    lease = received.buffer.take();
                    accepted = Some(captures.complete_ref(received.id, &received.completion));
                }));
                check_eq!(accepted, Some(!stale));
                let restored = lease.checked()?;
                check_eq!(from_mut(restored), address);
                check!(restored.iter().all(|byte| *byte == 0xA5));
                check_eq!(captures.screen(), screen);
                check_eq!(captures.pending().is_some(), stale);
                let Poll::Ready(returned) = send.as_mut().poll(&mut cx) else {
                    return Err("reply not returned".into());
                };
                check!(returned.buffer.is_none());
            }
        }
        Ok(())
    }

    /// Reusing one envelope across 32 acknowledged handoffs neither replays old replies nor loses ownership.
    ///
    /// # Errors
    /// Reports a missing or misordered ID, a replayed record or failed ownership return.
    #[test]
    fn repeated_handoffs_do_not_replay_old_replies_or_lose_a_lease() -> Result<(), String> {
        let channel = mailbox::Mailbox::new();
        let mut reply = Box::leak(Box::new(mailbox::Reply::new()));
        for id in 1..=32 {
            reply.id = id;
            reply.completion = ui::Completion::reset();
            let mut send = pin!(channel.publish(reply));
            let mut cx = Context::from_waker(Waker::noop());
            check!(send.as_mut().poll(&mut cx).is_pending());
            let mut observed = None;
            check!(channel.consume(|received| observed = Some(received.id)));
            check_eq!(observed, Some(id));
            let Poll::Ready(returned) = send.as_mut().poll(&mut cx) else {
                return Err("reply not returned".into());
            };
            reply = returned;
        }
        no_replay(&channel)?;
        Ok(())
    }
}
