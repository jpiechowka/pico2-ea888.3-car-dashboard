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
//! Real collector lifecycle with synthetic transport; never opens a device or port.
#[path = "../../firmware/ble-probe/src/request_state.rs"]
/// Actual cancellation intent and retained request generation shared with firmware.
pub mod bridge;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[path = "../../firmware/ble-probe/src/collection_flow.rs"]
/// Production sequencing exercised below the hardware boundary.
pub mod collection_flow;
#[path = "../../firmware/ble-probe/src/deadline.rs"]
/// Shared production monotonic deadline race.
pub mod identity_flow;
#[cfg(test)]
mod tests {
    //! Drive exact request, release and terminal publication transitions using scripted packets.
    extern crate alloc;
    use core::cell::{Cell, RefCell};
    use core::future::{pending, poll_fn};
    use core::pin::pin;
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};

    use dashboard_core::ble::canyonero::reads::ReadId;
    use dashboard_core::ble::canyonero::{
        CleanupOutcome,
        DecodeStatus,
        Epoch,
        Event,
        Session,
        Stage,
        collection as protocol,
    };
    use dashboard_core::discovery::collection::{Evidence, Update};
    use dashboard_core::discovery::{Probe, Request};

    use self::alloc::collections::VecDeque;
    use self::alloc::sync::Arc;
    use super::checks::{Checked as _, check, check_eq};
    use super::collection_flow::Transport;
    use super::identity_flow::Clock;
    use super::{bridge, collection_flow};

    /// One synthetic operation identity, independent of physical peers.
    const EPOCH: Epoch = Epoch {
        connection: 1,
        operation: 1,
        maintenance: 0,
    };

    /// Advances `session` through valid INFO at `now_ms`, returning its cleanup deadline.
    ///
    /// # Errors
    /// Returns an unexpected stage, request body or cleanup deadline.
    fn identified(
        session: &mut Session,
        now_ms: u64,
    ) -> Result<u64, String> {
        check_eq!(session.start(EPOCH, now_ms), Ok(Stage::Connecting));
        for (event, expected) in [
            (Event::Connected, Stage::Discovering),
            (Event::Discovered, Stage::TransportParameters),
            (Event::ParametersReady, Stage::OpeningCoc),
            (Event::ChannelOpened, Stage::SendingInfo),
        ] {
            check_eq!(session.event(EPOCH, now_ms, event), Ok(expected));
        }
        check_eq!(
            session.take_request(EPOCH, now_ms).checked()?.bytes(),
            &[0x1F, 0x11, 0, 0]
        );
        check_eq!(session.event(EPOCH, now_ms, Event::InfoSent), Ok(Stage::AwaitingInfo));
        check_eq!(
            session.receive(EPOCH, now_ms, b"\x1f\x91\x00\x09A\nB\nC\nD\nE"),
            Ok(DecodeStatus::Complete)
        );
        check_eq!(session.stage(), Stage::Closing);
        session.deadline_ms().checked()
    }

    /// Only explicit collector policy reserves a longer post-INFO window; cleanup cannot extend it.
    ///
    /// # Errors
    /// Returns a wrong cleanup deadline or renewed authority.
    #[test]
    fn collector_window_is_explicit_and_real_cleanup_only_shortens_it() -> Result<(), String> {
        check_eq!(identified(&mut Session::new(), 100)?, 5_100);
        let mut session = Session::new_for_collection();
        check_eq!(identified(&mut session, 100)?, 90_100);
        check!(session.take_request(EPOCH, 101).is_err());
        session.begin_link_cleanup(EPOCH, 80_100).checked()?;
        check_eq!(session.deadline_ms(), Some(85_100));
        session.begin_link_cleanup(EPOCH, 81_100).checked()?;
        check_eq!(session.deadline_ms(), Some(85_100));
        check!(session.outcome().is_none());
        let mut late = Session::new_for_collection();
        check_eq!(identified(&mut late, 100)?, 90_100);
        late.begin_link_cleanup(EPOCH, 89_100).checked()?;
        check_eq!(late.deadline_ms(), Some(90_100));
        Ok(())
    }

    /// Collector policy does not extend failures before valid INFO or admit stale cleanup owners.
    ///
    /// # Errors
    /// Returns a foreign cleanup acceptance or extended failure budget.
    #[test]
    fn collector_failed_identity_retains_short_cleanup_budget() -> Result<(), String> {
        let mut session = Session::new_for_collection();
        check_eq!(session.start(EPOCH, 0), Ok(Stage::Connecting));
        check_eq!(session.event(EPOCH, 100, Event::Cancel), Ok(Stage::Closing));
        check_eq!(session.deadline_ms(), Some(5_100));
        check!(
            session
                .begin_link_cleanup(Epoch { operation: 2, ..EPOCH }, 200)
                .is_err()
        );
        check_eq!(session.deadline_ms(), Some(5_100));
        session.begin_link_cleanup(EPOCH, 200).checked()?;
        check_eq!(session.deadline_ms(), Some(5_100));
        Ok(())
    }

    /// Explicit monotonic test clock; no wall-clock wait or hardware timer is used.
    #[derive(Default)]
    struct Time(
        /// Explicit boot-relative milliseconds selected between polls.
        AtomicU64,
    );
    impl Clock for Time {
        /// Returns the selected boot-relative milliseconds.
        fn now_ms(&self) -> u64 { self.0.load(Ordering::Relaxed) }

        /// Waits for selected time to reach `deadline_ms`, without wall-clock sleeping.
        async fn until(
            &self,
            deadline_ms: u64,
        ) {
            poll_fn(|_| {
                if self.0.load(Ordering::Relaxed) >= deadline_ms {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        }
    }
    /// Synthetic owned receive packet; its destructor records release before publication.
    struct Packet {
        /// Complete synthetic adapter envelope, owned until release.
        bytes: Vec<u8>,
        /// Shared number of packet-owner releases.
        drops: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Packet {
        /// Returns the immutable complete packet bytes, borrowed until this packet owner is released.
        fn as_ref(&self) -> &[u8] { &self.bytes }
    }
    impl Drop for Packet {
        /// Records exactly one owner release.
        fn drop(&mut self) {
            let released = self.drops.fetch_add(1, Ordering::Relaxed);
            assert!(released < usize::MAX, "packet release counter wrapped");
        }
    }
    /// Response mode for the second manifest row.
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    enum IdentifierReply {
        /// Complete positive single-frame response.
        #[default]
        Positive,
        /// Unsupported-DID negative response.
        Negative,
        /// Matching first frame requiring one CTS.
        Segmented,
        /// First frame with a different DID, forbidden to trigger CTS.
        Foreign,
    }
    /// Bounded scripted adapter below the production flow; records every attempted command.
    #[derive(Default)]
    struct Link {
        /// Ordered exact SDUs handed to the synthetic writer.
        sent: Vec<Vec<u8>>,
        /// Scripted complete or intentionally partial response fragments.
        replies: VecDeque<Vec<u8>>,
        /// Shared packet-owner release count.
        drops: Arc<AtomicUsize>,
        /// Suspend every writer after recording its bytes.
        blocked: bool,
        /// Optional one-based command index to suspend after recording bytes.
        block_at: Option<usize>,
        /// Simulates a changed bridge generation at the final write boundary.
        stale: bool,
        /// Returns only the first three bytes, then waits indefinitely.
        partial: bool,
        /// Scripted diagnostic response for the identifier row.
        identifier: IdentifierReply,
        /// One supplies a duplicate first SF; two supplies an early CF before CTS.
        queued_extra: u8,
        /// Zero is default01; one denies F186, two reports nondefault03.
        session_reply: u8,
    }
    impl Transport for Link {
        /// Owned packet exposing release order to assertions.
        type Sdu = Packet;

        /// Dequeues only a complete queued fixture, without polling or creating more input.
        /// Returns Some owned packet when queued, otherwise None; this fixture has no dequeue error.
        fn try_receive(&mut self) -> Result<Option<Self::Sdu>, protocol::Error> {
            Ok(self.replies.pop_front().map(|bytes| {
                Packet {
                    bytes,
                    drops: Arc::clone(&self.drops),
                }
            }))
        }

        /// Validates and records `request` against `session` at `clock` time, then scripts its
        /// exact correlated reply. Optional suspension retains unknown effects without completion.
        /// Returns unit after recording local completion, or the current epoch/state/timing rejection;
        /// an unexpected flow-control permit returns a state error without producing a reply.
        async fn send(
            &mut self,
            request: protocol::Request,
            session: &mut protocol::Session,
            clock: &impl Clock,
        ) -> Result<(), protocol::Error> {
            if self.stale {
                return Err(protocol::Error::Stale);
            }
            session.validate(request.token(), clock.now_ms())?;
            session.mark_attempt(request.token(), clock.now_ms())?;
            self.sent.push(request.bytes().to_vec());
            if self.blocked || self.block_at == Some(self.sent.len()) {
                pending::<()>().await;
            }
            let reply = match session.submission().ok_or(protocol::Error::State)?.command {
                protocol::Command::Voltage => vec![0x1F, 0x92, 0, 2, 0x30, 0x39],
                protocol::Command::Open => vec![0x1F, 0xB0, 0, 1, 7],
                protocol::Command::Arbitration => vec![0x1F, 0x80, 0, 0],
                protocol::Command::Read(id) => {
                    let [_, hi, lo] = id.request();
                    if self.session_reply == 1 && id == ReadId::ActiveSession {
                        vec![0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 3, 0x7F, 0x22, 0x31, 0, 0, 0, 0]
                    } else if self.session_reply == 2 && id == ReadId::ActiveSession {
                        vec![0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 4, 0x62, hi, lo, 3, 0, 0, 0]
                    } else if self.identifier == IdentifierReply::Negative && id == ReadId::OdxIdentifier {
                        vec![0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 3, 0x7F, 0x22, 0x31, 0, 0, 0, 0]
                    } else if matches!(self.identifier, IdentifierReply::Segmented | IdentifierReply::Foreign)
                        && id == ReadId::OdxIdentifier
                    {
                        vec![
                            0x1F,
                            0xB2,
                            0,
                            14,
                            7,
                            0,
                            0,
                            7,
                            0xE8,
                            0,
                            0x10,
                            10,
                            0x62,
                            hi,
                            if self.identifier == IdentifierReply::Foreign {
                                lo ^ 1
                            } else {
                                lo
                            },
                            b'A',
                            b'B',
                            b'C',
                        ]
                    } else {
                        vec![0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 4, 0x62, hi, lo, 1, 0, 0, 0]
                    }
                }
                protocol::Command::Close => vec![0x1F, 0xB1, 0, 1, 7],
                protocol::Command::FlowControl(_) => {
                    if self.identifier != IdentifierReply::Segmented {
                        return Err(protocol::Error::State);
                    }
                    vec![
                        0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 0x21, b'D', b'E', b'F', b'G', 0, 0, 0,
                    ]
                }
            };
            let extra = match (
                self.queued_extra,
                session.submission().ok_or(protocol::Error::State)?.command,
            ) {
                (1, protocol::Command::Read(ReadId::ActiveSession)) => Some(reply.clone()),
                (2, protocol::Command::Read(ReadId::OdxIdentifier)) => {
                    Some(vec![
                        0x1F, 0xB2, 0, 14, 7, 0, 0, 7, 0xE8, 0, 0x21, b'D', b'E', b'F', b'G', 0, 0, 0,
                    ])
                }
                _ => None,
            };
            self.replies.push_back(if self.partial {
                reply.get(..3).ok_or(protocol::Error::Frame)?.to_vec()
            } else {
                reply
            });
            if let Some(queued) = extra {
                self.replies.push_back(queued);
            }
            session.sent(request.token(), clock.now_ms())
        }

        /// Returns the next scripted packet, or waits until the outer deadline/cancellation.
        async fn receive(&mut self) -> Result<Self::Sdu, protocol::Error> {
            if self.replies.is_empty() {
                pending::<()>().await;
            }
            Ok(Packet {
                bytes: self.replies.pop_front().ok_or(protocol::Error::State)?,
                drops: Arc::clone(&self.drops),
            })
        }
    }
    /// Polls fully synchronous synthetic `work` once.
    /// Returns the future's ready output without installing a scheduler or advancing the clock.
    ///
    /// # Errors
    /// Returns an error when the scripted operation unexpectedly suspends.
    fn ready<T>(work: impl Future<Output = T>) -> Result<T, String> {
        let mut scripted = pin!(work);
        match scripted.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => Ok(value),
            Poll::Pending => Err("unexpected wait".into()),
        }
    }

    /// The complete finite trace uses one voltage/open/config,28 reads and one close; cleanup remains separate.
    ///
    /// # Errors
    /// Returns a missing release, command, update or final evidence mismatch.
    #[test]
    fn complete_collection_releases_packets_and_publishes_before_next_command() -> Result<(), String> {
        let clock = Time::default();
        let mut session = protocol::Session::new();
        let mut link = Link::default();
        let drops = Arc::clone(&link.drops);
        let updates = RefCell::new(Vec::new());
        let mut publication = collection_flow::Publication::new(0);
        let release_at_emit = Cell::new(None);
        let emit = async |update| {
            if matches!(
                update,
                Update::Voltage {
                    millivolts: _,
                    at_ms: _
                }
            ) {
                release_at_emit.set(Some(drops.load(Ordering::Relaxed)));
            }
            updates.borrow_mut().push(update);
        };
        check_eq!(
            ready(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &emit
            ))?,
            Ok(())
        );
        check_eq!(release_at_emit.get(), Some(1));
        check!(publication.successful());
        check_eq!(link.sent.len(), 32);
        check_eq!(link.sent.first().checked()?, &[0x1F, 0x12, 0, 0]);
        check_eq!(link.sent.get(1).checked()?, &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0]);
        check_eq!(link.sent.last().checked()?, &[0x1F, 0x31, 0, 1, 7]);
        check_eq!(
            updates
                .borrow()
                .iter()
                .filter(|update| {
                    matches!(
                        update,
                        Update::RowHeader {
                            id: _,
                            at_ms: _,
                            status: _,
                            length: _,
                            pending: _
                        }
                    )
                })
                .count(),
            28
        );
        check!(!updates.borrow().iter().any(|update| {
            matches!(
                update,
                Update::End {
                    at_ms: _,
                    completed: _,
                    fault: _,
                    cleanup: _,
                    last_submission: _
                }
            )
        }));
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        check!(matches!(
            updates.borrow().last(),
            Some(Update::End {
                completed: true,
                fault: None,
                cleanup: CleanupOutcome::Clean,
                at_ms: _,
                last_submission: _
            })
        ));
        let mut evidence = Evidence::new(0);
        for &update in updates.borrow().iter().skip(1) {
            check!(evidence.apply(update), "rejected {update:?}");
        }
        Ok(())
    }

    /// Preflight rejection and stale final writers never submit a byte.
    ///
    /// # Errors
    /// Returns unexpected egress or an incorrect admission error.
    #[test]
    fn capacity_and_current_owner_guard_precede_egress() -> Result<(), String> {
        for stale in [false, true] {
            let mut session = protocol::Session::new();
            let mut link = Link {
                stale,
                ..Default::default()
            };
            let clock = Time::default();
            let mut publication = collection_flow::Publication::new(0);
            check_eq!(
                ready(collection_flow::run(
                    &mut session,
                    EPOCH,
                    &clock,
                    &mut link,
                    &mut publication,
                    &async || stale,
                    &async |_| {}
                ))?,
                Err(if stale {
                    protocol::Error::Stale
                } else {
                    protocol::Error::Capacity
                })
            );
            check!(link.sent.is_empty());
        }
        Ok(())
    }

    /// Unsupported rows remain useful raw evidence, but a finished sequence cannot claim full success.
    ///
    /// # Errors
    /// Returns a lost negative row or incorrect success classification.
    #[test]
    fn negative_read_is_retained_and_prevents_clean_collection_success() -> Result<(), String> {
        let mut session = protocol::Session::new();
        let mut link = Link {
            identifier: IdentifierReply::Negative,
            ..Default::default()
        };
        let clock = Time::default();
        let mut publication = collection_flow::Publication::new(0);
        let updates = RefCell::new(Vec::new());
        check_eq!(
            ready(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &async |update| {
                    updates.borrow_mut().push(update);
                }
            ))?,
            Ok(())
        );
        check_eq!(link.sent.len(), 32);
        check!(updates.borrow().iter().any(|update| {
            matches!(
                update,
                Update::RowHeader {
                    status: protocol::ReadStatus::Negative(0x31),
                    id: _,
                    at_ms: _,
                    length: _,
                    pending: _
                }
            )
        }));
        check!(!publication.successful());
        Ok(())
    }

    /// Queued duplicates or premature CFs revoke the next permit before any additional command.
    ///
    /// # Errors
    /// Returns an accepted queued packet or additional command.
    #[test]
    fn queued_unexpected_packets_stop_before_next_read_or_cts() -> Result<(), String> {
        for queued_extra in [1, 2] {
            let mut session = protocol::Session::new();
            let mut link = Link {
                queued_extra,
                identifier: if queued_extra == 2 {
                    IdentifierReply::Segmented
                } else {
                    IdentifierReply::Positive
                },
                ..Default::default()
            };
            let clock = Time::default();
            let mut publication = collection_flow::Publication::new(0);
            check!(
                ready(collection_flow::run(
                    &mut session,
                    EPOCH,
                    &clock,
                    &mut link,
                    &mut publication,
                    &async || true,
                    &async |_| {}
                ))?
                .is_err()
            );
            check_eq!(
                link.sent.len(),
                if queued_extra == 1 { 4 } else { 5 },
                "queued input must prevent the next egress"
            );
        }
        Ok(())
    }

    /// Denied/nondefault F186 stops later reads but matching CLOSE and raw denial remain captureable.
    ///
    /// # Errors
    /// Returns a wrong early stop, row count or saved capture.
    #[test]
    fn early_session_stop_survives_real_flow_publication_and_final_capture() -> Result<(), String> {
        use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
        use dashboard_core::discovery::{Action, Advertisement, Input, InspectionItem, Peer, RadioPhase, ReportKind};
        for session_reply in [1, 2] {
            let mut session = protocol::Session::new();
            let mut link = Link {
                session_reply,
                ..Default::default()
            };
            let clock = Time::default();
            let mut publication = collection_flow::Publication::new(0);
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                updates.borrow_mut().push(update);
            };
            check_eq!(
                ready(collection_flow::run(
                    &mut session,
                    EPOCH,
                    &clock,
                    &mut link,
                    &mut publication,
                    &async || true,
                    &emit
                ))?,
                Ok(())
            );
            check!(!publication.successful());
            check_eq!(link.sent.len(), 5);
            ready(collection_flow::finish(
                &mut publication,
                &session,
                &clock,
                CleanupOutcome::Clean,
                &emit,
            ))?;
            let mut probe = Probe::new();
            probe.state_mut().identity_mode = true;
            probe.state_mut().collection_enabled = true;
            probe.state_mut().catalog.observe(Advertisement::new(
                Peer {
                    address: [1, 2, 3, 4, 5, 6],
                    random: false,
                },
                ReportKind::Connectable,
                -42,
                &[],
                0,
            ));
            check!(matches!(
                probe.input(Input::Click, 0).map(|request| request.action),
                Some(Action::Inspect(_))
            ));
            probe.state_mut().phase = RadioPhase::Paused;
            probe.state_mut().request.action = Action::Collect(probe.selected_device().checked()?.peer);
            for update in updates.into_inner() {
                probe.state_mut().inspection.accept(InspectionItem::Collection(update));
            }
            check_eq!(probe.state().inspection.malformed, 0);
            let evidence = probe.state().inspection.collection.as_ref().checked()?;
            check!(evidence.summary().completed);
            check!(!evidence.successful());
            let mut bytes = [0; 8192];
            let len = capture::encode(
                &probe,
                BuildIdentity {
                    source_digest: [1; 32],
                    cpu_hz: 150_000_000,
                    spi_hz: 37_500_000,
                    profile: BuildProfile::Stock,
                    source_identity_available: true,
                },
                1,
                &mut bytes,
            )
            .checked()?;
            let decoded = capture::decode(bytes.get(..len).checked()?).checked()?;
            check!(decoded.metadata().collection.checked()?.completed);
            check_eq!(decoded.metadata().collection_row_count, 28);
        }
        Ok(())
    }

    /// Back stops real pending collection work without losing its revision-tagged final evidence.
    ///
    /// # Errors
    /// Returns a stale cancellation, lost generation or incorrect terminal capture.
    #[test]
    fn retained_generation_cancel_finishes_and_exports_before_next_scan() -> Result<(), String> {
        use dashboard_core::discovery::{Action, Event as ProbeEvent, Input, InspectionItem};
        use embassy_futures::select::{Either, select};
        let mut selected = Probe::new();
        let request = confirm_collection(&mut selected)?;
        bridge::set_request(request);
        bridge::cancel_collection(0);
        bridge::cancel_collection(request.revision + 1);
        check!(!bridge::collection_cancelled(0));
        check!(!bridge::collection_cancelled(request.revision));
        let epoch = Epoch {
            connection: u64::from(request.revision),
            operation: u64::from(request.revision),
            maintenance: 0,
        };
        let shared = RefCell::new(selected);
        let clock = Time::default();
        clock.0.store(2, Ordering::Relaxed);
        let mut session = protocol::Session::new();
        let mut publication = collection_flow::Publication::new(2);
        let mut link = Link {
            block_at: Some(4),
            ..Default::default()
        };
        let emit = async |update| {
            shared.borrow_mut().event(ProbeEvent::Item {
                revision: request.revision,
                item: InspectionItem::Collection(update),
            });
        };
        {
            let cancelled = poll_fn(|_| {
                if bridge::collection_cancelled(request.revision) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            });
            let run = collection_flow::run(
                &mut session,
                epoch,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &emit,
            );
            let mut work = pin!(select(cancelled, run));
            let mut cx = Context::from_waker(Waker::noop());
            check!(work.as_mut().poll(&mut cx).is_pending());
            clock.0.store(3, Ordering::Relaxed);
            check!(shared.borrow_mut().input(Input::Back, 3).is_none());
            check!(shared.borrow().cancel_collection());
            check_eq!(shared.borrow().state().request, request);
            bridge::cancel_collection(request.revision);
            bridge::cancel_collection(request.revision);
            check!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Either::First(()))));
        }
        check_eq!(link.sent.len(), 4);
        check_eq!(session.cancel(epoch, clock.now_ms()), Err(protocol::Error::Cancelled));
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        let mut probe = shared.into_inner();
        check_cancelled_capture(&mut probe, request)?;
        check_eq!(
            bridge::request(),
            request,
            "cancel must not reissue the completed action"
        );
        check!(!bridge::collection_cancelled(request.revision + 1));
        let next = probe.input(Input::Back, 4).checked()?;
        check!(matches!(next.action, Action::Scan(true)));
        check!(next.revision != request.revision);
        bridge::set_request(next);
        bridge::cancel_collection(next.revision);
        check!(
            !bridge::collection_cancelled(next.revision),
            "Scan cannot acquire a collection stop marker"
        );
        Ok(())
    }

    /// Only a correlated FF can cause the actual flow to submit CTS; foreign echoes abort without CLOSE.
    ///
    /// # Errors
    /// Returns a wrong CTS decision or reassembled payload.
    #[test]
    fn correlated_multiframe_response_alone_permits_fixed_flow_control() -> Result<(), String> {
        for foreign_first_frame in [false, true] {
            let mut session = protocol::Session::new();
            let mut link = Link {
                identifier: if foreign_first_frame {
                    IdentifierReply::Foreign
                } else {
                    IdentifierReply::Segmented
                },
                ..Default::default()
            };
            let clock = Time::default();
            let mut publication = collection_flow::Publication::new(0);
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                updates.borrow_mut().push(update);
            };
            let result = ready(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &emit,
            ))?;
            if foreign_first_frame {
                check_eq!(result, Err(protocol::Error::Diagnostic));
                check_eq!(link.sent.len(), 5);
            } else {
                check_eq!(result, Ok(()));
                check_eq!(link.sent.len(), 33);
                check_eq!(
                    link.sent.get(5).checked()?,
                    &[0x1F, 0x33, 0, 9, 7, 0x30, 4, 5, 0, 0, 0, 0, 0]
                );
                let raw: Vec<_> = updates
                    .borrow()
                    .iter()
                    .filter_map(|update| {
                        if let Update::Chunk {
                            id: ReadId::OdxIdentifier,
                            bytes,
                            offset: _,
                        } = *update
                        {
                            Some(bytes.as_slice().to_vec())
                        } else {
                            None
                        }
                    })
                    .flatten()
                    .collect();
                check_eq!(raw, [0x62, 0xF1, 0x9E, b'A', b'B', b'C', b'D', b'E', b'F', b'G']);
            }
        }
        Ok(())
    }

    /// A pending writer can already have submitted bytes; cancellation and timeout preserve unknown effects.
    ///
    /// # Errors
    /// Returns a lost in-flight submission or a retry after interruption.
    #[test]
    fn interrupted_collection_send_retains_unknown_without_close_or_retry() -> Result<(), String> {
        for block_at in [1, 4] {
            for timeout in [false, true] {
                let mut session = protocol::Session::new();
                let mut link = Link {
                    block_at: Some(block_at),
                    ..Default::default()
                };
                let clock = Time::default();
                let mut publication = collection_flow::Publication::new(0);
                let updates = RefCell::new(Vec::new());
                let emit = async |update| {
                    updates.borrow_mut().push(update);
                };
                {
                    let mut work = pin!(collection_flow::run(
                        &mut session,
                        EPOCH,
                        &clock,
                        &mut link,
                        &mut publication,
                        &async || true,
                        &emit
                    ));
                    let mut cx = Context::from_waker(Waker::noop());
                    check!(work.as_mut().poll(&mut cx).is_pending());
                    if timeout {
                        clock.0.store(2000, Ordering::Relaxed);
                        check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(protocol::Error::Timeout)));
                    }
                }
                check_eq!(
                    session.cancel(EPOCH, clock.now_ms()),
                    Err(if timeout {
                        protocol::Error::Timeout
                    } else {
                        protocol::Error::Cancelled
                    })
                );
                ready(collection_flow::finish(
                    &mut publication,
                    &session,
                    &clock,
                    CleanupOutcome::Clean,
                    &emit,
                ))?;
                check_eq!(link.sent.len(), block_at);
                check_eq!(link.sent.first().checked()?, &[0x1F, 0x12, 0, 0]);
                if block_at == 4 {
                    check_eq!(
                        updates
                            .borrow()
                            .iter()
                            .filter(|update| matches!(update, Update::Attempt { id: _, at_ms: _ }))
                            .count(),
                        1
                    );
                }
                check!(matches!(
                    updates.borrow().last(),
                    Some(Update::End {
                        completed: false,
                        last_submission: Some(protocol::Submission {
                            state: protocol::SendState::InFlightUnknown,
                            command: _,
                            attempted_at_ms: _,
                            completed_at_ms: _
                        }),
                        at_ms: _,
                        fault: _,
                        cleanup: _
                    })
                ));
            }
        }
        Ok(())
    }

    /// A fragmented reply preserved by the actual parser is exported after receive cancellation.
    ///
    /// # Errors
    /// Returns an incorrect packet release or terminal prefix.
    #[test]
    fn interrupted_receive_preserves_terminal_prefix() -> Result<(), String> {
        let mut session = protocol::Session::new();
        let mut link = Link {
            partial: true,
            ..Default::default()
        };
        let clock = Time::default();
        let mut publication = collection_flow::Publication::new(0);
        let updates = RefCell::new(Vec::new());
        let emit = async |update| {
            updates.borrow_mut().push(update);
        };
        {
            let mut work = pin!(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &emit
            ));
            check!(work.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        check_eq!(session.cancel(EPOCH, clock.now_ms()), Err(protocol::Error::Cancelled));
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        check_eq!(link.drops.load(Ordering::Relaxed), 1);
        let raw: Vec<_> = updates
            .borrow()
            .iter()
            .filter_map(|update| {
                if let Update::TerminalChunk { bytes, offset: _ } = *update {
                    Some(bytes.as_slice().to_vec())
                } else {
                    None
                }
            })
            .flatten()
            .collect();
        check_eq!(raw, [0x1F, 0x92, 0]);
        check_eq!(link.sent.len(), 1);
        Ok(())
    }

    /// Missing core1 admission expires before a permit; Pending cleanup cannot fabricate End.
    ///
    /// # Errors
    /// Returns an admission or cleanup deadline mismatch.
    #[test]
    fn admission_deadline_and_cleanup_observation_are_required() -> Result<(), String> {
        let mut session = protocol::Session::new();
        let mut link = Link::default();
        let clock = Time::default();
        let mut publication = collection_flow::Publication::new(0);
        let updates = RefCell::new(Vec::new());
        let emit = async |update| {
            updates.borrow_mut().push(update);
        };
        {
            let admission = async || pending::<bool>().await;
            let mut work = pin!(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &admission,
                &emit
            ));
            let mut cx = Context::from_waker(Waker::noop());
            check!(work.as_mut().poll(&mut cx).is_pending());
            clock.0.store(2000, Ordering::Relaxed);
            check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(protocol::Error::Timeout)));
        }
        check!(link.sent.is_empty());
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Pending,
            &emit,
        ))?;
        check!(!updates.borrow().iter().any(|update| {
            matches!(
                update,
                Update::End {
                    at_ms: _,
                    completed: _,
                    fault: _,
                    cleanup: _,
                    last_submission: _
                }
            )
        }));
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::TimedOut,
            &emit,
        ))?;
        check!(matches!(
            updates.borrow().last(),
            Some(Update::End {
                fault: Some(protocol::Error::Timeout),
                cleanup: CleanupOutcome::TimedOut,
                at_ms: _,
                last_submission: _,
                completed: _
            })
        ));
        Ok(())
    }

    /// A ready admission reply crossing its original deadline or reversing time never grants voltage.
    ///
    /// # Errors
    /// Returns unexpected first-command authority or missing failure evidence.
    #[test]
    fn admission_completion_time_is_checked_before_first_permit() -> Result<(), String> {
        for (completed_ms, expected) in [(99, protocol::Error::Clock), (2_100, protocol::Error::Timeout)] {
            let clock = Time::default();
            clock.0.store(100, Ordering::Relaxed);
            let mut session = protocol::Session::new();
            let mut link = Link::default();
            let mut publication = collection_flow::Publication::new(100);
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                updates.borrow_mut().push(update);
            };
            let admit = async || {
                clock.0.store(completed_ms, Ordering::Relaxed);
                true
            };
            check_eq!(
                ready(collection_flow::run(
                    &mut session,
                    EPOCH,
                    &clock,
                    &mut link,
                    &mut publication,
                    &admit,
                    &emit
                ))?,
                Err(expected)
            );
            check!(link.sent.is_empty());
            check!(session.submission().is_none());
            // A later actual cleanup observation can flush retained failure evidence.
            clock.0.store(2_200, Ordering::Relaxed);
            ready(collection_flow::finish(
                &mut publication,
                &session,
                &clock,
                CleanupOutcome::Clean,
                &emit,
            ))?;
            let mut evidence = Evidence::new(100);
            for &update in updates.borrow().iter().skip(1) {
                check!(evidence.apply(update), "rejected {update:?}");
            }
            check_eq!(evidence.summary().fault, Some(expected));
            check!(!evidence.summary().completed);
        }
        Ok(())
    }

    /// Cancellation at a row publication await retains the header and exact bytes after packet release.
    ///
    /// # Errors
    /// Returns a duplicate header or incomplete row after cancellation.
    #[test]
    fn cancelled_row_publication_flushes_once_before_terminal_evidence() -> Result<(), String> {
        let mut session = protocol::Session::new();
        let mut link = Link::default();
        let clock = Time::default();
        let drops = Arc::clone(&link.drops);
        let mut publication = collection_flow::Publication::new(0);
        let updates = RefCell::new(Vec::new());
        let release_at_emit = Cell::new(None);
        let blocked = async |update| {
            if matches!(
                update,
                Update::RowHeader {
                    id: _,
                    at_ms: _,
                    status: _,
                    length: _,
                    pending: _
                }
            ) {
                release_at_emit.set(Some(drops.load(Ordering::Relaxed)));
                pending::<()>().await;
            }
            updates.borrow_mut().push(update);
        };
        {
            let mut work = pin!(collection_flow::run(
                &mut session,
                EPOCH,
                &clock,
                &mut link,
                &mut publication,
                &async || true,
                &blocked
            ));
            check!(work.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        check_eq!(release_at_emit.get(), Some(4));
        check_eq!(session.cancel(EPOCH, clock.now_ms()), Err(protocol::Error::Cancelled));
        let emit = async |update| {
            updates.borrow_mut().push(update);
        };
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        ready(collection_flow::finish(
            &mut publication,
            &session,
            &clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        let published = updates.borrow();
        check_eq!(link.sent.len(), 4);
        check_resumed_row(&published)?;
        Ok(())
    }

    /// Verify the terminal publication and exported cancellation for `probe` and its original `request`.
    ///
    /// # Errors
    /// Returns an evidence generation, cleanup, serialization or decoded fault mismatch.
    fn check_cancelled_capture(
        probe: &mut Probe,
        request: Request,
    ) -> Result<(), String> {
        use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
        use dashboard_core::discovery::{Event as ProbeEvent, ProbeError, RadioPhase};
        probe.event(ProbeEvent::InspectionEnd {
            revision: request.revision,
            at_ms: 3,
            cleanup_complete: true,
            disconnect_reason: None,
        });
        probe.event(ProbeEvent::State {
            revision: request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::Transport,
        });
        check_eq!(probe.state().request, request);
        check_eq!(probe.state().inspection.malformed, 0);
        check_eq!(
            probe
                .state()
                .inspection
                .collection
                .as_ref()
                .checked()?
                .summary()
                .ended_at_ms,
            Some(3)
        );
        let mut bytes = [0; 8192];
        let len = capture::encode(
            probe,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            3,
            &mut bytes,
        )
        .checked()?;
        let decoded = capture::decode(bytes.get(..len).checked()?).checked()?;
        check_eq!(
            decoded.metadata().collection.checked()?.fault,
            Some(protocol::Error::Cancelled)
        );
        Ok(())
    }
    /// Deliver the collector prompt and a separate click for the synthetic `selected` peer.
    ///
    /// # Errors
    /// Returns incorrect prompt ownership, missing frame identity or rejected confirmation.
    fn confirm_collection(selected: &mut Probe) -> Result<Request, String> {
        use dashboard_core::discovery::{Advertisement, Input, Peer, RadioPhase, ReportKind};

        selected.state_mut().identity_mode = true;
        selected.state_mut().collection_enabled = true;
        selected.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: false,
            },
            ReportKind::Connectable,
            -42,
            &[],
            0,
        ));
        selected.state_mut().phase = RadioPhase::Scanning;
        check!(selected.input(Input::Collect, 0).is_none());
        selected.collection_presented(selected.collection_prompt_id().checked()?, 1);
        let request = selected.input(Input::Click, 2).checked()?;
        selected.state_mut().phase = RadioPhase::Discovering;
        Ok(request)
    }
    /// Verify `published` contains one complete F186 row and one terminal observation.
    ///
    /// # Errors
    /// Returns a missing or duplicate header or end, or an unexpected payload.
    fn check_resumed_row(published: &[Update]) -> Result<(), String> {
        check_eq!(
            published
                .iter()
                .filter(|update| {
                    matches!(
                        update,
                        Update::RowHeader {
                            id: _,
                            at_ms: _,
                            status: _,
                            length: _,
                            pending: _
                        }
                    )
                })
                .count(),
            1
        );
        let raw: Vec<_> = published
            .iter()
            .filter_map(|update| {
                if let Update::Chunk {
                    bytes,
                    id: _,
                    offset: _,
                } = *update
                {
                    Some(bytes.as_slice().to_vec())
                } else {
                    None
                }
            })
            .flatten()
            .collect();
        check_eq!(raw, [0x62, 0xF1, 0x86, 1]);
        check_eq!(
            published
                .iter()
                .filter(|update| {
                    matches!(
                        update,
                        Update::End {
                            at_ms: _,
                            completed: _,
                            fault: _,
                            cleanup: _,
                            last_submission: _
                        }
                    )
                })
                .count(),
            1
        );
        Ok(())
    }
}
