//! Portable one-shot collector sequencing; the caller retains all owners through cancellation.
use core::pin::pin;

use dashboard_core::ble::canyonero::collection::{Command, Error, Event, ReadStatus, Request, Session};
use dashboard_core::ble::canyonero::reads::ReadId;
use dashboard_core::ble::canyonero::trace::{Step, Trace};
use dashboard_core::ble::canyonero::{CleanupOutcome, Epoch, Reason};
use dashboard_core::discovery::collection::Update;
use dashboard_core::discovery::{FailureReason, Payload};

use crate::identity_flow::{Clock, before};

/// Return the portable cause of an identity prelude failure `reason`.
/// Full identity details remain in their original evidence record.
pub(super) const fn prelude_error(reason: Reason) -> Error {
    match reason {
        Reason::TimedOut | Reason::CleanupTimedOut => Error::Timeout,
        Reason::TimeReversed | Reason::ClockOverflow => Error::Clock,
        Reason::Cancelled | Reason::Parked => Error::Cancelled,
        Reason::UnexpectedEvent => Error::State,
        Reason::Protocol(_) | Reason::UnexpectedEmptySdu | Reason::Eof => Error::Frame,
        Reason::Transport(_) | Reason::CleanupFailed => Error::Transport,
    }
}

/// Return the earlier identity `fault` in preference to a wrapper's inspection `reason`.
/// A generic transport fault still permits more precise capacity or timeout evidence.
pub(super) const fn inspection_error(
    reason: FailureReason,
    fault: Option<Reason>,
) -> Error {
    if let Some(first) = fault {
        let cause = prelude_error(first);
        if !matches!(cause, Error::Transport) {
            return cause;
        }
    }
    if matches!(reason, FailureReason::Timeout) {
        Error::Timeout
    } else if matches!(reason, FailureReason::Capacity) {
        Error::Capacity
    } else {
        Error::Transport
    }
}

/// One receive-window preparation outcome. Only allocation failure before any
/// grant or controller submission can be retried under the original permit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Window {
    /// One backed inbound credit, peer transmit allowance and idle receive path.
    Ready,
    /// The receive pool was empty before any signaling or state mutation.
    PoolBusy,
}

/// Narrow writer for nonforgeable collection permits on the already admitted INFO channel.
pub(super) trait Transport {
    /// Affine complete receive packet; the flow releases it before any publication await.
    type Sdu: AsRef<[u8]>;
    /// Synchronously dequeues at most one already complete SDU, returning None if empty.
    /// Must not poll a receive future, grant credits, register waiters or submit signaling.
    /// Check before issuing a permit and again after asynchronous preparation.
    ///
    /// # Errors
    /// Returns the transport failure before any new permit can be acquired.
    fn try_receive(&mut self) -> Result<Option<Self::Sdu>, Error>;
    /// Validate ownership synchronously, then lend the channel to one credit operation.
    /// A returned pool shortage guarantees no credit or I/O was attempted.
    ///
    /// # Errors
    /// Reject a stale owner before creating the future. All asynchronous link,
    /// signaling and stale-ingress errors are terminal.
    fn prepare(&mut self) -> Result<impl Future<Output = Result<Window, Error>>, Error>;
    /// Consumes `request` once on the current owner, validating its token against `session`
    /// and current external generation immediately before I/O at `clock` time. The writer
    /// must call `mark_attempt` before polling hardware and call `sent` immediately on local completion.
    /// Errors/cancellation may have partial effects; no retry or speculative CLOSE is permitted.
    /// Returns unit only after local SDU completion and session admission, or a terminal error;
    /// success does not establish a CAN acknowledgment or ECU receipt.
    ///
    /// # Errors
    /// Returns a stale permit, deadline, cancellation or transport failure.
    async fn send(
        &mut self,
        request: Request,
        session: &mut Session,
        clock: &impl Clock,
    ) -> Result<(), Error>;
    /// Returns the next owned SDU or terminal transport failure on the same channel.
    ///
    /// # Errors
    /// Returns the terminal channel failure.
    async fn receive(&mut self) -> Result<Self::Sdu, Error>;
}

/// Small resumable publication state; raw bytes remain in the externally owned protocol session.
pub(super) struct Publication {
    /// Timing and phase observations retained if the operation future is dropped.
    trace: Trace,
    /// Original permit issue time in boot milliseconds, absent before the first command.
    issued_ms: Option<u64>,
    /// Original explicit authorization time, pending until the event queue accepts Start.
    start: Option<u64>,
    /// One accepted protocol observation awaiting queue acceptance.
    event: Option<Update>,
    /// Current read and exactly which metadata and bytes have reached the queue.
    progress: RowProgress,
    /// Complete read results observed; 28 are required for full collection success.
    rows: u8,
    /// False after any negative or nondefault-session result; later rows cannot erase it.
    all_positive: bool,
    /// Matching CLOSE received; not physical connection cleanup.
    completed: bool,
    /// First portable-flow failure, including admission and writer errors.
    failure: Option<Error>,
    /// Terminal evidence and acknowledgment progress retained across cancellation.
    terminal: TerminalProgress,
}
/// Resumable queue acceptance for a single protocol read.
struct RowProgress {
    /// Current read identity; flow-control permits never replace its row.
    row: Option<ReadId>,
    /// Whether the current row's attempted timestamp reached the queue.
    attempted: bool,
    /// Whether the current row's local completion timestamp reached the queue.
    submitted: bool,
    /// Complete row payload length awaiting ordered chunk publication, in bytes.
    row_len: u8,
    /// Current row prefix accepted by the queue, in bytes.
    row_offset: u8,
}

/// Resumable queue acceptance for terminal evidence and link cleanup.
struct TerminalProgress {
    /// The queue accepted the frozen transport snapshot, prior to End.
    traced: bool,
    /// Terminal raw header accepted by the queue; cancellation cannot duplicate it.
    terminal_header: bool,
    /// Terminal prefix accepted by the queue, in bytes.
    terminal_offset: u16,
    /// Terminal cleanup observation accepted by the queue.
    ended: bool,
}
impl Publication {
    /// Retains authorization at boot-relative `at_ms`; performs no transport or queue work.
    /// Returns fresh resumable publication state with Start pending and no observed results.
    pub(super) const fn new(at_ms: u64) -> Self {
        Self {
            trace: Trace::new(),
            issued_ms: None,
            start: Some(at_ms),
            event: None,
            progress: RowProgress {
                row: None,
                attempted: false,
                submitted: false,
                row_len: 0,
                row_offset: 0,
            },
            rows: 0,
            all_positive: true,
            completed: false,
            failure: None,
            terminal: TerminalProgress {
                traced: false,
                terminal_header: false,
                terminal_offset: 0,
                ended: false,
            },
        }
    }

    /// Returns whether all 28 positive read results and matching CLOSE were observed without flow failure.
    /// Actual link cleanup remains an independent prerequisite for UI success.
    pub(super) fn successful(&self) -> bool {
        self.completed && self.all_positive && usize::from(self.rows) == ReadId::ALL.len() && self.failure.is_none()
    }

    /// Record the host's first complete SDU and count subsequent fragments of
    /// the OPEN reply at `received` boot milliseconds, even on a decoder error.
    fn observe_open(
        &mut self,
        received: u64,
    ) {
        if let Some(elapsed) = self.elapsed(received)
            && self.trace.sent_ms.is_some_and(|sent| sent <= elapsed)
        {
            self.trace.first_ms = self.trace.first_ms.or(Some(elapsed));
            self.trace.packets = self.trace.packets.saturating_add(1);
        }
    }

    /// Returns elapsed command milliseconds at boot time `now`. Reserve 65535
    /// for missing, reversed or unrepresentable offsets.
    fn elapsed(
        &self,
        now: u64,
    ) -> Option<u16> {
        let offset = now.checked_sub(self.issued_ms?)?;
        u16::try_from(offset).ok().filter(|&ms| ms != u16::MAX)
    }

    /// Freeze elapsed times from `session` at boot millisecond `now`, before cleanup.
    /// Backward clock faults must not make previously valid evidence unsaveable.
    fn freeze(
        &mut self,
        session: &Session,
        now: u64,
    ) {
        let elapsed = self.elapsed(now);
        self.trace.last_ms = elapsed;
        if let Some(last) = session.submission()
            && last.command == Command::Open
            && self.trace.opened_ms.is_none()
        {
            self.trace.stopped_ms = elapsed.filter(|&ms| {
                self.trace
                    .first_ms
                    .or(self.trace.sent_ms)
                    .or(self.trace.ready_ms)
                    .is_none_or(|prior| ms >= prior)
            });
        }
    }

    /// Revoke `session` for `epoch` at the first observed interruption `now` in boot ms.
    /// Freeze `cause` before teardown waits. An earlier session error remains authoritative.
    pub(super) fn interrupt(
        &mut self,
        session: &mut Session,
        epoch: Epoch,
        now: u64,
        cause: Error,
    ) {
        if self.failure.is_some() || self.completed {
            return;
        }
        let stopped = session.cancel(epoch, now);
        let first = match stopped {
            Err(Error::Cancelled | Error::Stale) | Ok(()) => cause,
            Err(error) => error,
        };
        self.failure = Some(first);
        self.freeze(session, now);
    }
}

/// Flushes pending `publication` metadata and row bytes borrowed from `session` through reliable
/// `emit`.
///
/// Queue acceptance advances offsets; cancellation preserves unaccepted work. The caller
/// must not mutate the session or issue another permit until this future completes.
///
/// # Errors
/// Returns a state error if the retained row no longer matches session evidence.
async fn publish_pending(
    publication: &mut Publication,
    session: &Session,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<(), Error> {
    if let Some(at_ms) = publication.start {
        emit(Update::Start { at_ms }).await;
        publication.start = None;
    }
    if let (Some(id), Some(submission)) = (publication.progress.row, session.submission())
        && submission.command == Command::Read(id)
    {
        if !publication.progress.attempted
            && let Some(at_ms) = submission.attempted_at_ms
        {
            emit(Update::Attempt { id, at_ms }).await;
            publication.progress.attempted = true;
        }
        if !publication.progress.submitted
            && let Some(at_ms) = submission.completed_at_ms
        {
            emit(Update::Submitted { id, at_ms }).await;
            publication.progress.submitted = true;
        }
    }
    if let Some(event) = publication.event {
        emit(event).await;
        publication.event = None;
    }
    if let Some(id) = publication.progress.row {
        while publication.progress.row_offset < publication.progress.row_len {
            let start = usize::from(publication.progress.row_offset);
            // Clipping to a byte-sized row length also bounds the final offset.
            let end = publication
                .progress
                .row_offset
                .saturating_add(64)
                .min(publication.progress.row_len);
            let bytes = session.evidence().1.get(start..usize::from(end)).ok_or(Error::State)?;
            emit(Update::Chunk {
                id,
                offset: publication.progress.row_offset,
                bytes: Payload::new(bytes),
            })
            .await;
            publication.progress.row_offset = end;
        }
    }
    Ok(())
}

/// Runs only after fresh valid INFO on the same channel.
///
/// `session`/`publication` must be owned
/// outside this cancelable future. `epoch` identifies the explicit operation; `clock` supplies
/// monotonic milliseconds; `admit` confirms pre-reserved worst-case capture capacity before any
/// permit within two seconds, with completion-clock reversal/equality rejected before start;
/// `emit` acknowledges queue acceptance. Returns after matching CLOSE or a terminal
/// error; caller must drop channel/link work and call finish only with actual cleanup evidence.
/// `transport` owns the already admitted INFO channel and validates every affine write permit.
///
/// # Errors
/// Returns the first admission, protocol, transport or evidence publication failure.
/// Cancellation is attempted immediately without issuing another command.
pub(super) async fn run(
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    transport: &mut impl Transport,
    publication: &mut Publication,
    admit: impl AsyncFn() -> bool + Copy,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<(), Error> {
    let result = {
        // Retain the future in one residence; its borrows end before terminal mutation.
        let work = pin!(run_inner(session, epoch, clock, transport, publication, admit, emit));
        work.await
    };
    if let Err(error) = result {
        publication.interrupt(session, epoch, clock.now_ms(), error);
        return Err(publication.failure.unwrap_or(error));
    }
    result
}

/// Return success if `transport` has no complete unsolicited SDU before the next write.
/// `session` keeps a bounded prefix for the current `epoch` at boot millisecond `now`.
///
/// # Errors
/// A lost transport or any queued bytes terminate this attempt, including before CLOSE.
fn require_empty(
    transport: &mut impl Transport,
    session: &mut Session,
    epoch: Epoch,
    now: u64,
) -> Result<(), Error> {
    if let Some(packet) = transport.try_receive()? {
        return session.reject_queued(epoch, now, packet.as_ref());
    }
    Ok(())
}

/// Prepare the one-use `request` on `transport` under the original `session` deadline.
///
/// `clock` supplies milliseconds. `epoch` guards unexpected input. `publication`
/// tracks delays even if cancellation drops this future. Return success for local
/// submission only. Never replay a send.
///
/// # Errors
/// Exhausted local retries, early input, stale authority, signal or send failure.
async fn submit(
    request: Request,
    transport: &mut impl Transport,
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    publication: &mut Publication,
) -> Result<(), Error> {
    // Both waits are local scheduling choices, never adapter or ECU timeouts.
    let mut backoffs = [10_u64, 30].into_iter();
    loop {
        publication.trace.step = Step::Credit;
        session.validate(request.token(), clock.now_ms())?;
        let window = {
            let preparation = pin!(transport.prepare()?);
            preparation.await
        };
        session.validate(request.token(), clock.now_ms())?;
        // A peer may have sent data while signaling or waiting for credit.
        // Recover an unexpected complete SDU even when preparation rejected it.
        if window.is_err() {
            require_empty(transport, session, epoch, clock.now_ms())?;
        }
        if window? == Window::Ready {
            break;
        }
        let delay = backoffs.next().ok_or(Error::Capacity)?;
        publication.trace.step = Step::Backoff;
        let wake = clock.now_ms().checked_add(delay).ok_or(Error::Clock)?;
        clock.until(wake).await;
        session.validate(request.token(), clock.now_ms())?;
        require_empty(transport, session, epoch, clock.now_ms())?;
        publication.trace.retries = publication.trace.retries.saturating_add(1);
    }
    publication.trace.prepared = publication.trace.prepared.saturating_add(1);
    let opening = session.submission().is_some_and(|last| last.command == Command::Open);
    if opening {
        publication.trace.ready_ms = publication.elapsed(clock.now_ms());
    }
    publication.trace.step = Step::Queue;
    require_empty(transport, session, epoch, clock.now_ms())?;
    publication.trace.step = Step::Submit;
    let result = transport.send(request, session, clock).await;
    if opening && let Some(sent) = session.submission().and_then(|last| last.completed_at_ms) {
        publication.trace.sent_ms = publication
            .elapsed(sent)
            .filter(|&ms| publication.trace.ready_ms.is_some_and(|ready| ready <= ms));
    }
    result
}

/// Executes run's admitted sequence with the same borrowed owners and bounded queue waits.
/// Any error is recorded by the outer run before return; cancellation is handled by its caller.
///
/// `session` retains protocol authority and raw evidence for explicit `epoch`; `clock` supplies
/// monotonic boot milliseconds. `transport` uses the existing INFO channel. `publication` retains
/// queue progress; `emit` acknowledges each accepted update. `admit` confirms reserved capacity
/// before the first permit. Returns unit on matching CLOSE or the first flow/protocol error.
///
/// # Errors
/// Returns the first operational error before granting any further permit.
async fn run_inner(
    session: &mut Session,
    epoch: Epoch,
    clock: &impl Clock,
    transport: &mut impl Transport,
    publication: &mut Publication,
    admit: impl AsyncFn() -> bool + Copy,
    emit: impl AsyncFn(Update) + Copy,
) -> Result<(), Error> {
    let admission_started = clock.now_ms();
    let admission_deadline = admission_started.checked_add(2_000).ok_or(Error::Clock)?;
    let admitted = before(
        clock,
        admission_deadline,
        pin!(async {
            publish_pending(publication, session, emit).await?;
            Ok::<bool, Error>(admit().await)
        }),
    )
    .await
    .map_err(race_error)??;
    // before retains a ready result even if its poll crossed the timer boundary.
    // Observe it, then refuse new authority for late or reversed completion time.
    let admitted_at = clock.now_ms();
    if admitted_at < admission_started {
        return Err(Error::Clock);
    }
    if admitted_at >= admission_deadline {
        return Err(Error::Timeout);
    }
    session.start(epoch, admitted_at, admitted)?;
    loop {
        let deadline = session.deadline_ms().ok_or(Error::State)?;
        publication.trace.step = Step::Publish;
        before(clock, deadline, pin!(publish_pending(publication, session, emit)))
            .await
            .map_err(race_error)??;
        if session.ready_for_request() {
            publication.trace.step = Step::Queue;
            require_empty(transport, session, epoch, clock.now_ms())?;
        }
        let issued = clock.now_ms();
        if let Some(request) = session.next_request(epoch, issued, true)? {
            publication.issued_ms = Some(issued);
            if let Some(submission) = session.submission()
                && let Command::Read(id) = submission.command
            {
                publication.progress.row = Some(id);
                publication.progress.attempted = false;
                publication.progress.submitted = false;
                publication.progress.row_len = 0;
                publication.progress.row_offset = 0;
            }
            let send_deadline = session.deadline_ms().ok_or(Error::State)?;
            before(
                clock,
                send_deadline,
                pin!(submit(request, transport, session, epoch, clock, publication)),
            )
            .await
            .map_err(race_error)??;
            continue;
        }
        publication.trace.step = Step::Receive;
        let packet = before(clock, deadline, pin!(transport.receive()))
            .await
            .map_err(race_error)??;
        publication.trace.step = Step::Decode;
        let received = clock.now_ms();
        if session.submission().is_some_and(|last| last.command == Command::Open) {
            publication.observe_open(received);
        }
        let observed = session.receive(epoch, received, packet.as_ref());
        drop(packet);
        let at_ms = clock.now_ms();
        publication.event = match observed? {
            Event::Pending | Event::FlowControlNeeded => None,
            Event::Voltage(millivolts) => Some(Update::Voltage { millivolts, at_ms }),
            Event::Opened(handle) => {
                publication.trace.opened_ms = publication.elapsed(received);
                Some(Update::Opened { handle, at_ms })
            }
            Event::Configured => Some(Update::Configured { at_ms }),
            Event::ReadComplete { id, status } => {
                publication.rows = publication.rows.checked_add(1).ok_or(Error::State)?;
                publication.all_positive &= status == ReadStatus::Positive;
                let Ok(length) = u8::try_from(session.evidence().1.len()) else {
                    return Err(Error::Capacity);
                };
                publication.progress.row_len = length;
                publication.progress.row_offset = 0;
                Some(Update::RowHeader {
                    id,
                    at_ms,
                    status,
                    length: publication.progress.row_len,
                    pending: session.pending_count(),
                })
            }
            Event::Finished => {
                publication.completed = true;
                publication.trace.step = Step::Closed;
                publication.freeze(session, at_ms);
                return Ok(());
            }
        };
    }
}

/// Flushes retained `publication` and latest raw `session` prefix before End at `clock` time.
/// `cleanup` must be the caller's actual terminal link observation; Pending emits nothing.
///
/// Reliable `emit` may wait beyond the operation deadline; cancellation preserves offsets.
/// This performs no I/O, never retries, and never infers peer/CAN delivery from local completion.
pub(super) async fn finish(
    publication: &mut Publication,
    session: &Session,
    clock: &impl Clock,
    cleanup: CleanupOutcome,
    emit: impl AsyncFn(Update) + Copy,
) {
    if cleanup == CleanupOutcome::Pending || publication.terminal.ended {
        return;
    }
    if let Err(failure) = publish_pending(publication, session, emit).await {
        publication.failure = publication.failure.or(Some(failure));
    }
    let (kind, bytes) = session.evidence();
    // The session currently retains at most 245 bytes. Refuse an oversized
    // future format instead of claiming a truncated capture was complete.
    if let Ok(length) = u16::try_from(bytes.len()) {
        if !publication.terminal.terminal_header {
            emit(Update::TerminalHeader { kind, length }).await;
            publication.terminal.terminal_header = true;
        }
        while publication.terminal.terminal_offset < length {
            let start = usize::from(publication.terminal.terminal_offset);
            let end = publication.terminal.terminal_offset.saturating_add(64).min(length);
            let Some(chunk) = bytes.get(start..usize::from(end)) else {
                publication.failure = publication.failure.or(Some(Error::State));
                break;
            };
            emit(Update::TerminalChunk {
                offset: publication.terminal.terminal_offset,
                bytes: Payload::new(chunk),
            })
            .await;
            publication.terminal.terminal_offset = end;
        }
    } else {
        publication.failure = publication.failure.or(Some(Error::Capacity));
    }
    let incomplete = (!publication.completed).then_some(Error::Cancelled);
    if !publication.terminal.traced {
        emit(Update::Trace(publication.trace)).await;
        publication.terminal.traced = true;
    }
    emit(Update::End {
        at_ms: clock.now_ms(),
        completed: publication.completed,
        fault: publication.failure.or_else(|| session.fault()).or(incomplete),
        cleanup,
        last_submission: session.submission(),
    })
    .await;
    publication.terminal.ended = true;
}

/// Map a deadline race `reason` to a collection error, returning state failure
/// for an unexpected result other than the timer expiry.
const fn race_error(reason: FailureReason) -> Error {
    if matches!(reason, FailureReason::Timeout) {
        Error::Timeout
    } else {
        Error::State
    }
}
