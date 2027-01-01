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
    use dashboard_core::ble::canyonero::trace::Step;
    use dashboard_core::ble::canyonero::{
        CleanupOutcome,
        DecodeStatus,
        Epoch,
        Event,
        Reason,
        Session,
        Stage,
        collection as protocol,
    };
    use dashboard_core::discovery::collection::{Evidence, Update};
    use dashboard_core::discovery::{FailureReason, Probe, Request, inspection_failed};

    use self::alloc::collections::VecDeque;
    use self::alloc::sync::Arc;
    use self::alloc::task::Wake;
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
    /// Simulated OPEN permit time in boot milliseconds. No real peer information is used.
    const OPEN_START: u64 = 299_155;
    /// Scripted boundary for one OPEN, independent of the voltage and ECU replies.
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    enum OpenScript {
        /// Supply a valid reply synchronously.
        #[default]
        Immediate,
        /// No complete OPEN reply arrives.
        Silent,
        /// Deliver the valid handle only when the simulated clock reaches this offset.
        Delayed(
            /// Milliseconds after the original OPEN permit.
            u64,
        ),
        /// Fail the credit signal, with uncertain effects.
        SignalFailure,
        /// Lose the link after local OPEN completion.
        ReceiveFailure,
    }

    /// Bounded scripted adapter below the production flow; records every attempted command.
    #[derive(Default)]
    struct Link {
        /// Shared clock for scheduling OPEN and recording each credit preparation.
        time: Arc<Time>,
        /// OPEN response or failure path selected by the fixture.
        open: OpenScript,
        /// Absolute boot millisecond of every attempted OPEN preparation, including failures.
        open_preparations: Vec<u64>,
        /// Local pool shortages before OPEN can be backed. Never consumes an SDU.
        busy: u8,
        /// Successful preparations before each application send.
        prepared: usize,
        /// Inject a complete unsolicited response while preparing OPEN.
        early_open: Option<Vec<u8>>,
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

        /// Return a scripted credit future after validating the local owner.
        ///
        /// # Errors
        /// Reject a stale owner, duplicate unspent window or failed credit signal.
        fn prepare(
            &mut self
        ) -> Result<impl Future<Output = Result<collection_flow::Window, protocol::Error>>, protocol::Error> {
            if self.stale {
                return Err(protocol::Error::Stale);
            }
            if self.prepared != self.sent.len() {
                return Err(protocol::Error::State);
            }
            Ok(async {
                if self.sent.len() == 1 {
                    self.open_preparations.push(self.time.now_ms());
                    if self.busy != 0 {
                        self.busy = self.busy.strict_sub(1);
                        return Ok(collection_flow::Window::PoolBusy);
                    }
                    if self.open == OpenScript::SignalFailure {
                        return Err(protocol::Error::Transport);
                    }
                    if let Some(raw) = self.early_open.take() {
                        self.replies.push_back(raw);
                    }
                }
                self.prepared = self.prepared.strict_add(1);
                Ok(collection_flow::Window::Ready)
            })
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
            if self.prepared != self.sent.len().strict_add(1) {
                return Err(protocol::Error::State);
            }
            session.mark_attempt(request.token(), clock.now_ms())?;
            self.sent.push(request.bytes().to_vec());
            if self.blocked || self.block_at == Some(self.sent.len()) {
                pending::<()>().await;
            }
            if self.sent.len() == 2 && matches!(self.open, OpenScript::Silent | OpenScript::ReceiveFailure) {
                return session.sent(request.token(), clock.now_ms());
            }
            let reply = match session.submission().ok_or(protocol::Error::State)?.command {
                protocol::Command::Voltage => vec![0x1F, 0x92, 0, 2, 0x35, 0x90],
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
        ///
        /// # Errors
        /// Reports a scripted disconnect, clock overflow or missing packet.
        async fn receive(&mut self) -> Result<Self::Sdu, protocol::Error> {
            if self.sent.len() == 2 {
                match self.open {
                    OpenScript::Silent => pending::<()>().await,
                    OpenScript::ReceiveFailure => return Err(protocol::Error::Transport),
                    OpenScript::Delayed(delay) => {
                        self.time
                            .until(OPEN_START.checked_add(delay).ok_or(protocol::Error::Clock)?)
                            .await;
                    }
                    OpenScript::Immediate | OpenScript::SignalFailure => {}
                }
            }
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

    /// Final simulated poll result or an external interruption of a pending owner.
    #[derive(Clone, Copy)]
    enum Exit {
        /// The flow returns without intervention.
        Returned(
            /// Expected completion or first failure.
            Result<(), protocol::Error>,
        ),
        /// The outer supervisor drops the pending flow and revokes its permit.
        Interrupted(
            /// First failure observed before cleanup.
            protocol::Error,
        ),
    }

    /// Poll the real flow on `link` at each pending `waits` offset and once more
    /// at `end`, in milliseconds from OPEN. Check `exit` and return published evidence.
    ///
    /// # Errors
    /// Reports timing drift, unexpected completion or missing terminal evidence.
    fn drive_open(
        link: &mut Link,
        waits: &[u64],
        end: u64,
        exit: Exit,
    ) -> Result<Evidence, String> {
        let time = Arc::clone(&link.time);
        let clock = time.as_ref();
        let mut session = protocol::Session::new();
        let mut publication = collection_flow::Publication::new(OPEN_START);
        let events = RefCell::new(Vec::new());
        let record = async |update| events.borrow_mut().push(update);
        {
            let mut work = pin!(collection_flow::run(
                &mut session,
                EPOCH,
                clock,
                link,
                &mut publication,
                &async || true,
                &record
            ));
            let mut cx = Context::from_waker(Waker::noop());
            for &offset in waits {
                clock
                    .0
                    .store(OPEN_START.checked_add(offset).checked()?, Ordering::Relaxed);
                check!(
                    work.as_mut().poll(&mut cx).is_pending(),
                    "completed early at {offset} ms"
                );
            }
            clock.0.store(OPEN_START.checked_add(end).checked()?, Ordering::Relaxed);
            let expected = match exit {
                Exit::Returned(result) => Poll::Ready(result),
                Exit::Interrupted(_) => Poll::Pending,
            };
            check_eq!(work.as_mut().poll(&mut cx), expected);
        }
        if let Exit::Interrupted(reason) = exit {
            publication.interrupt(&mut session, EPOCH, clock.now_ms(), reason);
        }
        // Even a later interruption past OPEN expiry cannot rewrite the original cause.
        clock.0.store(OPEN_START + 5_010, Ordering::Relaxed);
        publication.interrupt(&mut session, EPOCH, clock.now_ms(), protocol::Error::Cancelled);
        finish_resumed(&mut publication, &session, clock, &events)?;
        let mut evidence = Evidence::new(OPEN_START);
        let published = events.borrow();
        check!(matches!(published.first(), Some(Update::Start { at_ms: OPEN_START })));
        for &update in published.iter().skip(1) {
            check!(evidence.apply(update), "duplicate or invalid publication {update:?}");
        }
        let expected = match exit {
            Exit::Returned(result) => result.err(),
            Exit::Interrupted(reason) => Some(reason),
        };
        check_eq!(evidence.summary().fault, expected);
        check_eq!(evidence.summary().ended_at_ms, Some(OPEN_START + 5_010));
        check_eq!(evidence.summary().cleanup, CleanupOutcome::Clean);
        check_eq!(evidence.summary().adapter_mv, Some(13_712));
        check_eq!(link.sent.first().checked()?, &[0x1F, 0x12, 0, 0]);
        Ok(evidence)
    }

    /// Suspend terminal `publication` before trace acceptance, then again before
    /// End. Resume against the same `session`, `clock` and accepted `events`.
    ///
    /// # Errors
    /// Returns an early completion, a missing suspension or repeated trace.
    fn finish_resumed(
        publication: &mut collection_flow::Publication,
        session: &protocol::Session,
        clock: &Time,
        events: &RefCell<Vec<Update>>,
    ) -> Result<(), String> {
        for block_trace in [true, false] {
            let blocked = async |update| {
                if matches!(update, Update::Trace(_)) && block_trace
                    || matches!(
                        update,
                        Update::End {
                            at_ms: _,
                            completed: _,
                            fault: _,
                            cleanup: _,
                            last_submission: _
                        }
                    )
                {
                    pending::<()>().await;
                }
                events.borrow_mut().push(update);
            };
            let mut finish = pin!(collection_flow::finish(
                publication,
                session,
                clock,
                CleanupOutcome::Clean,
                &blocked,
            ));
            check!(
                finish
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            check_eq!(
                events
                    .borrow()
                    .iter()
                    .filter(|item| matches!(item, Update::Trace(_)))
                    .count(),
                usize::from(!block_trace)
            );
        }
        let emit = async |update| events.borrow_mut().push(update);
        ready(collection_flow::finish(
            publication,
            session,
            clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        ready(collection_flow::finish(
            publication,
            session,
            clock,
            CleanupOutcome::Clean,
            &emit,
        ))?;
        Ok(())
    }

    /// Returns unit when silent OPEN and a simultaneous deadline reply each leave
    /// one locally completed OPEN with no handle, CLOSE, arbitration or ECU reads.
    ///
    /// # Errors
    /// Reports a retry, an advanced command or incorrect timeout evidence.
    #[test]
    fn silent_open_and_deadline_tie_freeze_before_cleanup_without_replay() -> Result<(), String> {
        for open in [OpenScript::Silent, OpenScript::Delayed(5_000)] {
            let mut link = Link {
                open,
                ..Default::default()
            };
            let evidence = drive_open(
                &mut link,
                &[0, 2_000, 4_999],
                5_000,
                Exit::Returned(Err(protocol::Error::Timeout)),
            )?;
            check_eq!(link.sent.len(), 2);
            check_eq!(link.sent.get(1).checked()?, &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0]);
            check_eq!(link.open_preparations, [OPEN_START]);
            let summary = evidence.summary();
            check_eq!(summary.handle, None);
            check!(!summary.configured && !summary.completed && !evidence.successful());
            check!(evidence.terminal().is_empty());
            check_eq!(
                summary.last_submission,
                Some(protocol::Submission {
                    command: protocol::Command::Open,
                    state: protocol::SendState::LocallyComplete,
                    attempted_at_ms: Some(OPEN_START),
                    completed_at_ms: Some(OPEN_START),
                })
            );
            let trace = summary.trace.checked()?;
            check_eq!(trace.step, Step::Receive);
            check_eq!((trace.ready_ms, trace.sent_ms), (Some(0), Some(0)));
            check_eq!((trace.first_ms, trace.opened_ms, trace.packets), (None, None, 0));
            check_eq!((trace.stopped_ms, trace.last_ms), (Some(5_000), Some(5_000)));
            for id in ReadId::ALL {
                check_eq!(evidence.row(id).attempted_at_ms(), None);
            }
        }
        Ok(())
    }

    /// Returns unit when the shorter submission deadline stops an in-flight
    /// OPEN without a reply wait or replay, even after both local pool retries.
    ///
    /// # Errors
    /// Reports an incorrect attempt time, lost uncertainty or renewed deadline.
    #[test]
    fn pending_open_send_expires_from_permit_even_after_retry_waits() -> Result<(), String> {
        let mut link = Link {
            busy: 2,
            block_at: Some(2),
            ..Default::default()
        };
        let evidence = drive_open(
            &mut link,
            &[0, 10, 40, 1_999],
            2_000,
            Exit::Returned(Err(protocol::Error::Timeout)),
        )?;
        check_eq!(link.sent.len(), 2);
        let last = evidence.summary().last_submission.checked()?;
        check_eq!(last.command, protocol::Command::Open);
        check_eq!(last.attempted_at_ms, Some(OPEN_START + 40));
        check_eq!(last.completed_at_ms, None);
        check_eq!(last.state, protocol::SendState::InFlightUnknown);
        let trace = evidence.summary().trace.checked()?;
        check_eq!(trace.step, Step::Submit);
        check_eq!(
            (trace.ready_ms, trace.sent_ms, trace.stopped_ms),
            (Some(40), None, Some(2_000))
        );
        Ok(())
    }

    /// Returns unit when local pool waits preserve the original deadline and a
    /// delayed handle advances the manifest exactly once.
    ///
    /// # Errors
    /// Reports an incorrect retry schedule, delayed response or repeated command.
    #[test]
    fn pool_recovery_and_delayed_open_share_one_permit() -> Result<(), String> {
        let mut link = Link {
            busy: 2,
            open: OpenScript::Delayed(4_999),
            ..Default::default()
        };
        let evidence = drive_open(
            &mut link,
            &[0, 9, 10, 39, 40, 2_000, 4_998],
            4_999,
            Exit::Returned(Ok(())),
        )?;
        check_eq!(link.open_preparations, [OPEN_START, OPEN_START + 10, OPEN_START + 40]);
        check_eq!(link.sent.len(), 32);
        check_eq!(link.sent.get(1).checked()?, &[0x1F, 0x30, 0, 6, 0, 0, 7, 0xA1, 0x20, 0]);
        check_eq!(link.sent.get(2).checked()?.get(..5).checked()?, &[0x1F, 0x34, 0, 15, 7]);
        check!(evidence.successful());
        let trace = evidence.summary().trace.checked()?;
        check_eq!((trace.retries, trace.prepared), (2, 32));
        check_eq!((trace.ready_ms, trace.sent_ms), (Some(40), Some(40)));
        check_eq!(
            (trace.first_ms, trace.opened_ms, trace.packets),
            (Some(4_999), Some(4_999), 1)
        );
        check_eq!(trace.stopped_ms, None);
        check_eq!(trace.step, Step::Closed);
        // The real publication order, including interrupted trace delivery, must
        // satisfy live checks as well as the older saved-summary contract.
        let mut model = Probe::new();
        let storage = &mut model.state_mut().inspection.collection;
        check!(storage.start(OPEN_START));
        *storage.as_mut().checked()? = evidence;
        check!(!inspection_failed(&model), "clean flow rejected by live indication");
        let active = model.state_mut().inspection.collection.as_mut().checked()?;
        active.summary_mut().trace = None;
        check!(active.successful(), "preserve pre-trace summary semantics");
        check!(inspection_failed(&model), "missing live trace must block green");
        Ok(())
    }

    /// Returns unit when exhaustion or cancellation during local waits prevents
    /// the first OPEN submission. The original observation survives delayed cleanup.
    ///
    /// # Errors
    /// Reports granted authority, excess retries or changed terminal evidence.
    #[test]
    fn pool_exhaustion_and_backoff_cancellation_never_submit_open() -> Result<(), String> {
        let mut link = Link {
            busy: 3,
            ..Default::default()
        };
        let exhausted = drive_open(
            &mut link,
            &[0, 9, 10, 39],
            40,
            Exit::Returned(Err(protocol::Error::Capacity)),
        )?;
        check_eq!(link.open_preparations, [OPEN_START, OPEN_START + 10, OPEN_START + 40]);
        check_eq!(link.sent.len(), 1);
        let trace = exhausted.summary().trace.checked()?;
        check_eq!(
            (trace.step, trace.retries, trace.stopped_ms),
            (Step::Credit, 2, Some(40))
        );
        check_eq!(
            exhausted.summary().last_submission.checked()?.state,
            protocol::SendState::NotAttempted
        );

        let mut blocked = Link {
            busy: 2,
            ..Default::default()
        };
        let cancelled = drive_open(
            &mut blocked,
            &[0, 10],
            39,
            Exit::Interrupted(protocol::Error::Cancelled),
        )?;
        check_eq!(blocked.open_preparations, [OPEN_START, OPEN_START + 10]);
        check_eq!(blocked.sent.len(), 1);
        let stopped = cancelled.summary().trace.checked()?;
        check_eq!(
            (stopped.step, stopped.retries, stopped.stopped_ms),
            (Step::Backoff, 1, Some(39))
        );
        check_eq!(stopped.sent_ms, None);
        Ok(())
    }

    /// Returns unit when a complete unsolicited handle during preparation
    /// revokes the outstanding permit and remains available as raw evidence.
    ///
    /// # Errors
    /// Reports missing evidence or a command issued after premature ingress.
    #[test]
    fn early_handle_after_credit_cannot_authorize_open_or_arbitration() -> Result<(), String> {
        let mut link = Link {
            early_open: Some(vec![0x1F, 0xB0, 0, 1, 7]),
            ..Default::default()
        };
        let evidence = drive_open(&mut link, &[], 0, Exit::Returned(Err(protocol::Error::Frame)))?;
        check_eq!(link.sent.len(), 1);
        check_eq!(link.drops.load(Ordering::Relaxed), 2);
        check_eq!(evidence.terminal(), &[0x1F, 0xB0, 0, 1, 7]);
        check_eq!(evidence.summary().handle, None);
        check_eq!(
            evidence.summary().last_submission.checked()?.state,
            protocol::SendState::NotAttempted
        );
        let trace = evidence.summary().trace.checked()?;
        check_eq!((trace.step, trace.sent_ms, trace.packets), (Step::Queue, None, 0));
        Ok(())
    }

    /// Returns unit when signaling and receive errors retain transport failure
    /// while an externally interrupted receive keeps its original stop cause.
    ///
    /// # Errors
    /// Reports a retry after signaling, changed failure attribution or lost timing.
    #[test]
    fn transport_loss_and_user_interruption_keep_the_first_observation() -> Result<(), String> {
        for (open, expected, sends) in [
            (OpenScript::SignalFailure, Step::Credit, 1),
            (OpenScript::ReceiveFailure, Step::Receive, 2),
        ] {
            let mut link = Link {
                open,
                ..Default::default()
            };
            let evidence = drive_open(&mut link, &[], 0, Exit::Returned(Err(protocol::Error::Transport)))?;
            check_eq!(link.open_preparations, [OPEN_START]);
            check_eq!(link.sent.len(), sends);
            let trace = evidence.summary().trace.checked()?;
            check_eq!((trace.step, trace.retries), (expected, 0));
            check_eq!(trace.sent_ms, (sends == 2).then_some(0));
        }
        for reason in [protocol::Error::Cancelled, protocol::Error::Transport] {
            let mut link = Link {
                open: OpenScript::Silent,
                ..Default::default()
            };
            let evidence = drive_open(&mut link, &[0], 4_998, Exit::Interrupted(reason))?;
            check_eq!(link.sent.len(), 2);
            let trace = evidence.summary().trace.checked()?;
            check_eq!((trace.step, trace.stopped_ms), (Step::Receive, Some(4_998)));
        }
        Ok(())
    }

    /// Returns unit when an interrupted prelude retains the observed stage's
    /// cause without ever creating a command permit or inferring user action.
    ///
    /// # Errors
    /// Reports an unexpected fault classification or fabricated submission.
    #[test]
    fn prelude_and_inspection_faults_survive_without_submission() -> Result<(), String> {
        for (reason, expected) in [
            (Reason::TimedOut, protocol::Error::Timeout),
            (Reason::Cancelled, protocol::Error::Cancelled),
            (Reason::TimeReversed, protocol::Error::Clock),
            (Reason::Eof, protocol::Error::Frame),
            (Reason::UnexpectedEmptySdu, protocol::Error::Frame),
            (Reason::CleanupFailed, protocol::Error::Transport),
            (Reason::UnexpectedEvent, protocol::Error::State),
        ] {
            let mut session = protocol::Session::new();
            let mut publication = collection_flow::Publication::new(0);
            publication.interrupt(&mut session, EPOCH, 0, collection_flow::prelude_error(reason));
            let events = RefCell::new(Vec::new());
            finish_resumed(&mut publication, &session, &Time::default(), &events)?;
            let mut evidence = Evidence::new(0);
            for &update in events.borrow().iter().skip(1) {
                check!(evidence.apply(update));
            }
            check_eq!(evidence.summary().fault, Some(expected));
            check_eq!(evidence.summary().last_submission, None);
            check_eq!(evidence.summary().trace.checked()?.step, Step::Admission);
        }
        for (reason, expected) in [
            (FailureReason::Capacity, protocol::Error::Capacity),
            (FailureReason::Timeout, protocol::Error::Timeout),
            (FailureReason::Disconnected, protocol::Error::Transport),
            (FailureReason::Hci(0x16), protocol::Error::Transport),
        ] {
            check_eq!(collection_flow::inspection_error(reason, None), expected);
            check_eq!(
                collection_flow::inspection_error(reason, Some(Reason::CleanupFailed)),
                expected
            );
            check_eq!(
                collection_flow::inspection_error(reason, Some(Reason::TimeReversed)),
                protocol::Error::Clock
            );
            check_eq!(
                collection_flow::inspection_error(reason, Some(Reason::UnexpectedEmptySdu)),
                protocol::Error::Frame
            );
        }
        Ok(())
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

    /// Counts explicit hints without polling the radio as a side effect.
    #[derive(Default)]
    struct IntentWakes(
        /// Number of radio-task wakes requested since construction.
        AtomicUsize,
    );

    impl Wake for IntentWakes {
        /// Count one wake from an intent change or a synchronous publication during registration.
        fn wake(self: Arc<Self>) { let _previous = self.0.fetch_add(1, Ordering::Relaxed); }
    }

    /// Under joined DMA polls, recheck intent only on first poll or an actual hint.
    ///
    /// # Errors
    /// Returns an error on a lost wake, repeated idle intent checks or unverified readiness.
    #[test]
    fn radio_change_waiter_rechecks_after_registration_and_coalesces_bursts() -> Result<(), String> {
        use super::bridge::intent::Notice;
        let hint = Notice::new();
        let counter = Arc::new(IntentWakes::default());
        let waker = Waker::from(Arc::clone(&counter));
        let mut cx = Context::from_waker(&waker);
        let checks = AtomicUsize::new(0);
        let generation = AtomicUsize::new(1);
        let mut wait = pin!(hint.wait(|| {
            if checks.fetch_add(1, Ordering::Relaxed) == 0 {
                // A notification arriving inside the registration/recheck window
                // must schedule another poll even if this observation is stale.
                hint.notify();
            }
            generation.load(Ordering::Acquire) != 1
        }));
        check!(wait.as_mut().poll(&mut cx).is_pending());
        check_eq!(counter.0.load(Ordering::Relaxed), 1);
        for _ in 0..10_000_u32 {
            check!(wait.as_mut().poll(&mut cx).is_pending());
        }
        check_eq!(checks.load(Ordering::Relaxed), 2);
        for next in 2..=4 {
            generation.store(next, Ordering::Release);
            hint.notify();
        }
        check!(wait.as_mut().poll(&mut cx).is_ready());
        check_eq!(checks.load(Ordering::Relaxed), 3);
        // A newly installed waiter must see a change that predated its first poll.
        ready(hint.wait(|| generation.load(Ordering::Acquire) != 1))?;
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
            let cancelled = bridge::wait(request.revision, true);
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
            let counter = Arc::new(IntentWakes::default());
            let waker = Waker::from(Arc::clone(&counter));
            let mut cx = Context::from_waker(&waker);
            check!(work.as_mut().poll(&mut cx).is_pending());
            clock.0.store(3, Ordering::Relaxed);
            check!(shared.borrow_mut().input(Input::Back, 3).is_none());
            check!(shared.borrow().cancel_collection());
            check_eq!(shared.borrow().state().request, request);
            let before = counter.0.load(Ordering::Relaxed);
            bridge::cancel_collection(request.revision);
            bridge::cancel_collection(request.revision);
            check_eq!(counter.0.load(Ordering::Relaxed), before.strict_add(1));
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
        // An early stop remains authoritative for active work. A post-cleanup
        // listener must ignore it and cannot replay the same Collect request.
        ready(bridge::wait(request.revision, true))?;
        let mut changed = pin!(bridge::wait(request.revision, false));
        let mut cx = Context::from_waker(Waker::noop());
        check!(changed.as_mut().poll(&mut cx).is_pending());
        bridge::set_request(request);
        check!(changed.as_mut().poll(&mut cx).is_pending());
        bridge::set_request(next);
        check!(changed.as_mut().poll(&mut cx).is_ready());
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
