//! Portable one-shot collector sequencing; the caller retains all owners through cancellation.
use core::pin::pin;

use dashboard_core::ble::canyonero::collection::{Command, Error, Event, ReadStatus, Request, Session};
use dashboard_core::ble::canyonero::reads::ReadId;
use dashboard_core::ble::canyonero::{CleanupOutcome, Epoch};
use dashboard_core::discovery::collection::Update;
use dashboard_core::discovery::{FailureReason, Payload};

use crate::identity_flow::{Clock, before};

/// Narrow writer for nonforgeable collection permits on the already admitted INFO channel.
pub(super) trait Transport {
    /// Affine complete receive packet; the flow releases it before any publication await.
    type Sdu: AsRef<[u8]>;
    /// Synchronously dequeues at most one already complete SDU, returning None if empty.
    /// Must not poll a receive future, grant credits, register waiters or submit signaling.
    /// The normal awaited receive remains responsible for credit replenishment.
    ///
    /// # Errors
    /// Returns the transport failure before any new permit can be acquired.
    fn try_receive(&mut self) -> Result<Option<Self::Sdu>, Error>;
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
        // Preserve the first failure if cancellation or publication also fails.
        publication.failure = publication.failure.or(Some(error));
        // Keep the timeout observation before cancellation. A stale call must
        // leave its successor alone. Every active rejection retires the permit.
        if error == Error::Timeout
            && let Err(expiry) = session.tick(epoch, clock.now_ms())
        {
            debug_assert!(
                expiry == Error::Stale || session.fault() == Some(expiry),
                "unlatched timer fault"
            );
        }
        let stopped = session.cancel(epoch, clock.now_ms());
        debug_assert!(
            matches!(stopped, Err(Error::Stale)) || (stopped.is_err() && session.finished()),
            "cancellation must retire the active command"
        );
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
        before(clock, deadline, pin!(publish_pending(publication, session, emit)))
            .await
            .map_err(race_error)??;
        if session.ready_for_request()
            && let Some(packet) = transport.try_receive()?
        {
            let rejected = session.reject_queued(epoch, clock.now_ms(), packet.as_ref());
            drop(packet);
            return Err(rejected.err().unwrap_or(Error::State));
        }
        if let Some(request) = session.next_request(epoch, clock.now_ms(), true)? {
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
            before(clock, send_deadline, pin!(transport.send(request, session, clock)))
                .await
                .map_err(race_error)??;
            continue;
        }
        let packet = before(clock, deadline, pin!(transport.receive()))
            .await
            .map_err(race_error)??;
        let observed = session.receive(epoch, clock.now_ms(), packet.as_ref());
        drop(packet);
        let at_ms = clock.now_ms();
        publication.event = match observed? {
            Event::Pending | Event::FlowControlNeeded => None,
            Event::Voltage(millivolts) => Some(Update::Voltage { millivolts, at_ms }),
            Event::Opened(handle) => Some(Update::Opened { handle, at_ms }),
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
