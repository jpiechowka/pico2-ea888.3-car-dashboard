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
//! Pure diagnostic-client token, epoch, ISO-TP and deadline regressions; no adapter or ECU traffic.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use core::ops::ControlFlow::{self, Break, Continue};

    use dashboard_host_validation::diagnostics::CanFrame;
    use dashboard_host_validation::diagnostics::client::{Client, Event, Failure, Response, TransactionError};
    use dashboard_host_validation::diagnostics::request::Request;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a standard 0x7E8 frame carrying `bytes`; rejects payloads beyond eight bytes.
    ///
    /// # Errors
    /// Reports a payload larger than eight bytes.
    fn frame(bytes: &[u8]) -> Result<CanFrame, String> { CanFrame::new(0x7E8, bytes).checked() }
    /// Returns an epoch 1 client with `request` started at 0ms and its exact TX token completed at 1ms.
    ///
    /// # Errors
    /// An invalid request or mismatched completion fails initialization.
    fn started(request: Request) -> Result<Client, String> {
        let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
        let tx = client.start(request, 0).checked()?;
        check!(matches!(client.tx_completed(tx.token, 1), Ok(Event::Ignored)));
        Ok(client)
    }

    /// Returns success if only the current TX completion admits a reply and duplicate or older tokens
    /// cannot authorize the next generation.
    ///
    /// # Errors
    /// A stale ticket affected the current generation or its owned payload.
    #[test]
    fn one_request_waits_for_current_tx_and_rejects_stale_completions() -> Result<(), String> {
        let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
        let tx = client.start(Request::Obd(5), 0).checked()?;
        check_eq!(client.start(Request::Obd(0x42), 0), Err(TransactionError::Busy));
        check!(matches!(
            client.receive(&frame(&[3, 0x41, 5, 70])?, 1, 0),
            Ok(Continue(Event::Ignored))
        ));
        check_eq!(
            client.tx_completed(tx.token, 1),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        check_eq!(client.tx_completed(tx.token, 1), Err(TransactionError::StaleTx));
        let Break(reply) = client.receive(&frame(&[3, 0x41, 5, 70])?, 1, 2).checked()? else {
            return Err(format!("expected Break(reply) at {}:{}", file!(), line!()));
        };
        check_eq!(reply.request, Request::Obd(5));
        check_eq!(reply.bytes.as_slice(), &[70]);
        check_eq!(reply.received_at_ms, 2);
        check_eq!(reply.epoch, 1);
        check_eq!(reply.ecu, 0x7E8);
        let next = client.start(Request::Obd(5), 3).checked()?;
        check_eq!(client.tx_completed(tx.token, 3), Err(TransactionError::StaleTx));
        check_eq!(
            client.tx_completed(next.token, 4),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        let Break(later) = client.receive(&frame(&[3, 0x41, 5, 71])?, 1, 5).checked()? else {
            return Err(format!("expected Break(later) at {}:{}", file!(), line!()));
        };
        check!(later.generation > reply.generation);
        check_eq!(later.bytes.as_slice(), &[71], "second generation owns its own bytes");
        check_eq!(
            reply.bytes.as_slice(),
            &[70],
            "receiver reuse retains the first generation"
        );
        Ok(())
    }

    /// Returns success if foreign PID replies neither extend the first-response deadline nor complete or
    /// contaminate the matching request.
    ///
    /// # Errors
    /// A foreign reply changed the expected response timeout or bytes.
    #[test]
    fn foreign_reply_does_not_extend_deadline_or_pollute_matching_payload() -> Result<(), String> {
        let mut client = started(Request::Obd(5))?;
        for now in 2..=500 {
            check_eq!(
                client.receive(&frame(&[3, 0x41, 0x0F, 70])?, 1, now),
                Ok(Continue(Event::Ignored))
            );
        }
        check!(matches!(
            client.tick(502),
            Ok(Event::Failed {
                reason: Failure::ResponseTimeout,
                request: _
            })
        ));
        check_eq!(
            client.receive(&frame(&[3, 0x41, 5, 70])?, 1, 503),
            Ok(Continue(Event::Ignored))
        );
        Ok(())
    }

    /// Returns success if late positive and negative single frames leave a segmented DID reply intact
    /// before and after flow-control completion.
    ///
    /// # Errors
    /// A late single frame displaced a segmented response or consumed its flow-control token.
    #[test]
    fn late_foreign_single_frame_cannot_abort_an_active_segmented_reply_or_its_fc() -> Result<(), String> {
        for acknowledge_first in [false, true] {
            let mut client = started(Request::ReadDid(0xF190))?;
            let Continue(Event::FlowControl(fc)) = client
                .receive(&frame(&[0x10, 10, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 2)
                .checked()?
            else {
                return Err(format!(
                    "expected Continue(Event::FlowControl(fc)) at {}:{}",
                    file!(),
                    line!()
                ));
            };
            if acknowledge_first {
                check_eq!(
                    client.tx_completed(fc.token, 3),
                    Ok(Event::Ignored),
                    "current ticket accepted"
                );
            }
            check_eq!(
                client.receive(&frame(&[3, 0x41, 5, 70])?, 1, 4),
                Ok(Continue(Event::Ignored))
            );
            check_eq!(
                client.receive(&frame(&[3, 0x7F, 1, 0x78])?, 1, 4),
                Ok(Continue(Event::Ignored))
            );
            if !acknowledge_first {
                check_eq!(
                    client.tx_completed(fc.token, 5),
                    Ok(Event::Ignored),
                    "current ticket accepted"
                );
            }
            check!(matches!(
                client.receive(&frame(&[0x21, 4, 5, 6, 7])?, 1, 6),
                Ok(Break(_))
            ));
        }
        Ok(())
    }

    /// Returns success if a foreign single frame near expiry leaves the consecutive-frame deadline
    /// unchanged.
    ///
    /// # Errors
    /// An unrelated frame moved the consecutive-frame deadline.
    #[test]
    fn foreign_single_frame_does_not_extend_consecutive_frame_deadline() -> Result<(), String> {
        let mut client = started(Request::ReadDid(0xF190))?;
        let Continue(Event::FlowControl(fc)) = client
            .receive(&frame(&[0x10, 10, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 2)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::FlowControl(fc)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check_eq!(
            client.tx_completed(fc.token, 3),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        check_eq!(
            client.receive(&frame(&[3, 0x41, 5, 70])?, 1, 1000),
            Ok(Continue(Event::Ignored))
        );
        check!(matches!(
            client.tick(1004),
            Ok(Event::Failed {
                reason: Failure::Transport(_),
                request: _
            })
        ));
        Ok(())
    }

    /// Returns success if each block requires its own flow-control token and stale callbacks cannot advance
    /// the clock or authorize later blocks.
    ///
    /// # Errors
    /// The client accepted a token from an earlier request or block.
    #[test]
    fn request_and_previous_block_tokens_cannot_authorize_later_flow_control() -> Result<(), String> {
        let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
        let request = client.start(Request::ReadDid(0xF190), 0).checked()?;
        check_eq!(
            client.tx_completed(request.token, 1),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        let Continue(Event::FlowControl(first)) = client
            .receive(&frame(&[0x10, 41, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 2)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::FlowControl(first)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check_eq!(
            client.tx_completed(request.token, 10_000),
            Err(TransactionError::StaleTx)
        );
        check_eq!(
            client.tx_completed(first.token, 3),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        for sequence in 1..=3 {
            check_eq!(
                client.receive(&frame(&[0x20 | sequence, 1, 2, 3, 4, 5, 6, 7])?, 1, 4),
                Ok(Continue(Event::Pending))
            );
        }
        let Continue(Event::FlowControl(second)) =
            client.receive(&frame(&[0x24, 1, 2, 3, 4, 5, 6, 7])?, 1, 5).checked()?
        else {
            return Err(format!("expected second block flow control at {}:{}", file!(), line!()));
        };
        check!(first.token != second.token);
        check_eq!(client.tx_completed(first.token, 10_000), Err(TransactionError::StaleTx));
        check_eq!(
            client.tx_completed(request.token, 10_000),
            Err(TransactionError::StaleTx)
        );
        check_eq!(
            client.tx_completed(second.token, 6),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        check!(matches!(
            client.receive(&frame(&[0x25, 1, 2, 3, 4, 5, 6, 7])?, 1, 7),
            Ok(Break(_))
        ));
        Ok(())
    }

    /// Returns success if NRC 0x78 responses respect count and time limits and valid segments cannot extend
    /// the five-second budget.
    ///
    /// # Errors
    /// Pending limits, block acceptance or the total transaction deadline differed from the trace.
    #[test]
    fn pending_response_has_finite_count_and_cannot_move_the_hard_deadline() -> Result<(), String> {
        let mut client = started(Request::ReadDid(0xF190))?;
        for now in [100, 900, 1700] {
            check_eq!(
                client.receive(&frame(&[3, 0x7F, 0x22, 0x78])?, 1, now),
                Ok(Continue(Event::Pending))
            );
        }
        check!(matches!(
            client.receive(&frame(&[3, 0x7F, 0x22, 0x78])?, 1, 1800),
            Ok(Continue(Event::Failed {
                reason: Failure::PendingLimit,
                request: _
            }))
        ));
        let mut pending_client = started(Request::ReadDid(0xF190))?;
        check_eq!(
            pending_client.receive(&frame(&[3, 0x7F, 0x22, 0x78])?, 1, 400),
            Ok(Continue(Event::Pending))
        );
        check!(matches!(
            pending_client.tick(1401),
            Ok(Event::Failed {
                reason: Failure::ResponseTimeout,
                request: _
            })
        ));
        let mut segmented = started(Request::ReadDid(0xF190))?;
        let Continue(Event::FlowControl(fc)) = segmented
            .receive(&frame(&[0x10, 200, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 400)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::FlowControl(fc)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check_eq!(
            segmented.tx_completed(fc.token, 401),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        // Valid progress keeps N_Cr alive, but cannot extend the request's total budget.
        for sequence in 1..=5 {
            let now = u64::from(sequence) * 900;
            let event = segmented
                .receive(&frame(&[0x20 | sequence, 1, 2, 3, 4, 5, 6, 7])?, 1, now)
                .checked()?;
            if sequence == 4 {
                let Continue(Event::FlowControl(block_control)) = event else {
                    return Err(format!(
                        "expected Continue(Event::FlowControl(block_control)) at {}:{}",
                        file!(),
                        line!()
                    ));
                };
                check_eq!(
                    segmented.tx_completed(block_control.token, now),
                    Ok(Event::Ignored),
                    "current ticket accepted"
                );
            } else {
                check_eq!(event, Continue(Event::Pending));
            }
        }
        check!(matches!(
            segmented.tick(5001),
            Ok(Event::Failed {
                reason: Failure::TotalTimeout,
                request: _
            })
        ));
        Ok(())
    }

    /// Returns success if overflow flow control finishes transmitting before terminal failure and client
    /// and event storage stay bounded.
    ///
    /// # Errors
    /// Overflow signaling, ticket retirement or the client storage budget diverged.
    #[test]
    fn oversized_first_response_sends_overflow_before_finishing_and_tokens_stay_bounded() -> Result<(), String> {
        check!(size_of::<Client>() <= 512);
        check!(size_of::<Event>() <= 320);
        check!(size_of::<ControlFlow<Response, Event>>() <= 320);
        let mut client = started(Request::ReadDid(0xF190))?;
        let Continue(Event::Overflow(fc)) = client
            .receive(&frame(&[0x11, 1, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 490)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::Overflow(fc)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check_eq!(*fc.frame.data().first().checked()?, 0x32);
        check!(matches!(
            client.tx_completed(fc.token, 550),
            Ok(Event::Failed {
                reason: Failure::Oversized,
                request: _
            })
        ));
        check_eq!(client.tx_completed(fc.token, 551), Err(TransactionError::StaleTx));
        check_eq!(client.start(Request::Obd(5), 552).checked()?.frame.id(), 0x7E0);
        Ok(())
    }

    /// Returns success if abort and epoch changes retire prior flow-control tokens while the next
    /// generation still assembles.
    ///
    /// # Errors
    /// An old flow-control ticket was accepted or the new generation failed to assemble.
    #[test]
    fn flow_control_tokens_cannot_be_reused_after_abort_or_across_epochs() -> Result<(), String> {
        let mut client = started(Request::ReadDid(0xF190))?;
        let Continue(Event::FlowControl(fc)) = client
            .receive(&frame(&[0x10, 10, 0x62, 0xF1, 0x90, 1, 2, 3])?, 1, 2)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::FlowControl(fc)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check!(matches!(
            client.receive(&frame(&[0x21, 4, 5, 6, 7])?, 1, 3),
            Ok(Continue(Event::Failed {
                reason: Failure::Transport(_),
                request: _
            }))
        ));
        client.change_epoch(2, 4).checked()?;
        let next = client.start(Request::ReadDid(0xF190), 4).checked()?;
        check_eq!(
            client.tx_completed(next.token, 5),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        let Continue(Event::FlowControl(new_fc)) = client
            .receive(&frame(&[0x10, 10, 0x62, 0xF1, 0x90, 1, 2, 3])?, 2, 6)
            .checked()?
        else {
            return Err(format!(
                "expected Continue(Event::FlowControl(new_fc)) at {}:{}",
                file!(),
                line!()
            ));
        };
        check_eq!(client.tx_completed(fc.token, 7), Err(TransactionError::StaleTx));
        check_eq!(
            client.tx_completed(new_fc.token, 7),
            Ok(Event::Ignored),
            "current ticket accepted"
        );
        let Break(reply) = client.receive(&frame(&[0x21, 4, 5, 6, 7])?, 2, 8).checked()? else {
            return Err(format!("expected Break(reply) at {}:{}", file!(), line!()));
        };
        check_eq!(reply.bytes.as_slice(), &[1, 2, 3, 4, 5, 6, 7]);
        check_eq!(client.change_epoch(2, 9), Err(TransactionError::Epoch));
        Ok(())
    }

    /// Returns success if TX timeout requires a new epoch and malformed negatives, reversed time and
    /// invalid addresses never produce samples.
    ///
    /// # Errors
    /// A timed-out transaction allowed premature reuse or a rejected response became data.
    #[test]
    fn tx_timeout_requires_new_transport_epoch_and_malformed_or_negative_replies_are_not_samples() -> Result<(), String>
    {
        let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
        let tx = client.start(Request::Obd(5), 0).checked()?;
        check!(matches!(
            client.tick(101),
            Ok(Event::Failed {
                reason: Failure::TxTimeout,
                request: _
            })
        ));
        check_eq!(client.start(Request::Obd(5), 102), Err(TransactionError::WireFault));
        check_eq!(client.tx_completed(tx.token, 102), Err(TransactionError::StaleTx));
        client.change_epoch(2, 103).checked()?;
        check_eq!(client.start(Request::Obd(5), 104).checked()?.frame.id(), 0x7E0);
        let mut negative = started(Request::Obd(5))?;
        check!(matches!(
            negative.receive(&frame(&[3, 0x7F, 1, 0x12])?, 1, 2),
            Ok(Continue(Event::Negative { nrc: 0x12, request: _ }))
        ));
        let mut malformed = started(Request::Obd(5))?;
        check!(matches!(
            malformed.receive(&frame(&[4, 0x7F, 1, 0x78, 0])?, 1, 2),
            Ok(Continue(Event::Failed {
                reason: Failure::Reply(_),
                request: _
            }))
        ));
        let mut reversed = started(Request::Obd(5))?;
        check_eq!(reversed.tick(0), Err(TransactionError::Clock));
        check_eq!(Client::new(0x800, 0x7E8, 1).err(), Some(TransactionError::Address));
        check_eq!(Client::new(0x7E0, 0x7E8, 0).err(), Some(TransactionError::Epoch));
        Ok(())
    }
}
