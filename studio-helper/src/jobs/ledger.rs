//! Serialized job summaries, bounded event retention and authoritative Setup ledger projection.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_helper_protocol::{JobId, OperationKind, SessionId};
//! use studio_helper::jobs::store::JobStore;
//! let result = SessionId::new("a".repeat(32)).and_then(|session| {
//!     let mut jobs = JobStore::new(session);
//!     let id = JobId::new("b".repeat(32))?;
//!     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
//!     let key = &opened.job_id;
//!     jobs.cancel(key)?;
//!     Ok(jobs
//!         .summaries()
//!         .first()
//!         .is_some_and(|job| job.cancel_requested && !job.events_closed))
//! });
//! assert_eq!(result, Ok(true), "cancellation awaits producer closure");
//! ```
use alloc::collections::VecDeque;
use core::fmt;
use std::time::{Instant, SystemTime};

use dashboard_helper_protocol::setup::{
    SetupContinuationResult,
    SetupDirection,
    SetupExecutor,
    SetupFailure,
    SetupLeaseFrame,
    SetupLeasePeer,
    SetupLedger,
    SetupPlan,
    SetupStepId,
    SetupStepOutcome,
};
use dashboard_helper_protocol::{
    Anomalies,
    ArtifactId,
    BoundedVec,
    DeviceId,
    Error,
    Event,
    EventBatch,
    EventKind,
    FirmwareObservation,
    FirmwareStage,
    JobId,
    JobSummary,
    Level,
    OperationKind,
    PollRequest,
    RawExit,
    SessionId,
    Source,
    StageId,
    StageState,
    StageSummary,
    TerminalCause,
    Text,
    UtcAvailability,
    Wire as _,
    WriteOutcome,
    encode,
};

use super::ingress::LogLoss;
use super::logs::LogInput;
use super::time::{checked_millis, monotonic_elapsed, utc_millis};

#[derive(Clone)]
/// One job's control state and lossy diagnostic history; sequence exhaustion does not close control mutation.
struct Job {
    /// Validated public projection; closure is separate from terminal stage state.
    summary: JobSummary,
    /// Last at most 1024 serialized-bounded events, oldest first.
    records: VecDeque<Event>,
    /// Next sequence, starting at one; MAX is an exhaustion sentinel and never emitted.
    next: u64,
    /// Saturating count of retained-history evictions, separate from producer output loss.
    dropped: u64,
    /// Monotonic clock origin for this job.
    start: Instant,
    /// Last published nondecreasing elapsed milliseconds.
    elapsed: u64,
    /// At most 256 validated log inputs awaiting append; never used for control messages.
    pending: VecDeque<LogInput>,
    /// Authoritative private ledger for Setup only; other operations use stage transitions.
    setup: Option<SetupLedger>,
}
/// Single serialized state owner: all mutation requires exclusive access. Native
/// adapters send control directly; the lossy queue carries only sanitized logs.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::SessionId;
/// use studio_helper::jobs::store::JobStore;
/// let ledger = SessionId::new("a".repeat(32)).map(JobStore::new);
/// assert!(
///     ledger.is_ok_and(|jobs| jobs.summaries().is_empty()),
///     "empty session"
/// );
/// ```
pub struct JobStore {
    /// Session attached to every job and event batch.
    session: SessionId,
    /// At most 16 retained jobs in admission order; no new job while any remains unclosed.
    jobs: VecDeque<Job>,
    /// Last 16 evicted identities distinguishing Expired from unknown.
    tombstones: VecDeque<JobId>,
}

impl fmt::Debug for JobStore {
    /// Write job and eviction counts without identities or logs to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// The diagnostic shows one retained job without revealing its ID.
    /// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("JobStore")
            .field("jobs_count", &self.jobs.len())
            .field("tombstones_count", &self.tombstones.len())
            .finish_non_exhaustive()
    }
}
impl JobStore {
    /// Returns an empty store bound to `session`; no process or worker is started.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::SessionId;
    /// use studio_helper::jobs::store::JobStore;
    /// let empty =
    ///     SessionId::new("a".repeat(32)).map(|session| JobStore::new(session).summaries().is_empty());
    /// assert_eq!(empty, Ok(true), "new ledger");
    /// ```
    #[must_use = "retain the session ledger for all job operations"]
    #[inline]
    pub const fn new(session: SessionId) -> Self {
        Self {
            session,
            jobs: VecDeque::new(),
            tombstones: VecDeque::new(),
        }
    }

    /// Returns retained index for `id`, Expired for a retained tombstone, otherwise `NotFoundOrUnavailable`.
    ///
    /// # Errors
    ///
    /// An evicted ID still in the tombstones is expired. An unknown ID is unavailable.
    ///
    /// Polling the current ID returns its exact retained events.
    /// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn index(
        &self,
        id: &JobId,
    ) -> Result<usize, Error> {
        self.jobs.iter().position(|j| j.summary.job_id == *id).ok_or_else(|| {
            if self.tombstones.contains(id) {
                Error::Expired
            } else {
                Error::NotFoundOrUnavailable
            }
        })
    }

    /// Applies `update` to a bounded control candidate for open `id`; returns lookup/Closed/callback/validation errors
    /// atomically. Commits only summary, setup ledger and elapsed time; event history, pending inputs and sequence
    /// are not replaced. A panic in `update` leaves this store unchanged, but cannot undo effects outside the
    /// candidate.
    ///
    /// # Errors
    ///
    /// Lookup, closure, callback or candidate validation failure prevents publication.
    ///
    /// A cancelled setup step remains active after an attempted early seal.
    /// See [`setup_step_remains_active_until_real_completion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn change(
        &mut self,
        id: &JobId,
        update: impl FnOnce(&mut Job) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let index = self.index(id)?;
        let current = self.jobs.get_mut(index).ok_or(Error::InvalidState)?;
        if current.summary.events_closed {
            return Err(Error::Closed);
        }
        let mut candidate = Job {
            summary: current.summary.clone(),
            records: VecDeque::new(),
            next: current.next,
            dropped: current.dropped,
            start: current.start,
            elapsed: current.elapsed,
            pending: current.pending.clone(),
            setup: current.setup.clone(),
        };
        update(&mut candidate)?;
        candidate.summary.validate()?;
        current.summary = candidate.summary;
        current.setup = candidate.setup;
        current.elapsed = candidate.elapsed;
        Ok(())
    }

    /// Returns a newly admitted summary for unique `id` and non-Setup `operation`; `retry_of` optionally names a
    /// retained prior job of the same kind. Returns Busy while any job is unclosed, or
    /// identity/retry/state/validation errors. Successful admission can evict the oldest of 16 closed jobs; this
    /// records intent only, without starting native work.
    ///
    /// # Errors
    ///
    /// Rejects overlapping work, Setup without a plan, reused IDs, incompatible retries and invalid summaries.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, OperationKind, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let first = JobStore::start(&mut jobs, id, OperationKind::DeviceScan, None)?;
    ///     JobStore::start(&mut jobs, first.job_id, OperationKind::DeviceScan, None)
    /// });
    /// assert!(matches!(result, Err(Error::Busy)), "one live job");
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        id: JobId,
        operation: OperationKind,
        retry_of: Option<JobId>,
    ) -> Result<JobSummary, Error> {
        self.start_core(id, operation, retry_of, None)
    }

    /// Returns a new Setup summary for unique `id`, immutable `plan`, and optional retained same-kind `retry_of`.
    /// Uses the same single-open-job and 16-job retention rules as start; returns admission/projection errors
    /// atomically.
    ///
    /// # Errors
    ///
    /// Rejects overlapping work, reused IDs, missing or mismatched retries and invalid plan projections.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupPlan,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{Error, JobId, SessionId, SetupStage, ToolId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let step = SetupStepId {
    ///         tool: ToolId::Rustup,
    ///         stage: SetupStage::Check,
    ///         command: SetupCommand::Version,
    ///     };
    ///     let executor = SetupExecutor::OriginalOwner;
    ///     let plan = SetupPlan::new(
    ///         vec![SetupAssignment { step, executor }],
    ///         DelegationShape::Cold,
    ///     )?;
    ///     let opened = JobStore::start_setup(&mut jobs, id, plan.clone(), None)?;
    ///     JobStore::start_setup(&mut jobs, opened.job_id, plan, None)
    /// });
    /// assert!(matches!(result, Err(Error::Busy)), "overlapping plans");
    /// ```
    #[inline]
    pub fn start_setup(
        &mut self,
        id: JobId,
        plan: SetupPlan,
        retry_of: Option<JobId>,
    ) -> Result<JobSummary, Error> {
        self.start_core(id, OperationKind::Setup, retry_of, Some(SetupLedger::new(plan)))
    }

    /// Returns a fresh summary for `id`/`operation`, optional retained `retry_of`, and `setup` ledger required exactly
    /// for Setup. Rejects open-job contention, reused/tombstoned IDs and mismatched retries before retention
    /// eviction.
    ///
    /// # Errors
    ///
    /// Busy, mismatched operation, repeated ID, invalid retry or rejected summary leaves retained jobs unchanged.
    ///
    /// A fresh scan starts without a prior job or setup plan.
    /// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn start_core(
        &mut self,
        id: JobId,
        operation: OperationKind,
        retry_of: Option<JobId>,
        setup: Option<SetupLedger>,
    ) -> Result<JobSummary, Error> {
        if self.jobs.iter().any(|j| !j.summary.events_closed) {
            return Err(Error::Busy);
        }
        if (operation == OperationKind::Setup) != setup.is_some() {
            return Err(Error::InvalidState);
        }
        if self.jobs.iter().any(|j| j.summary.job_id == id) || self.tombstones.contains(&id) {
            return Err(Error::InvalidState);
        }
        if let Some(previous) = retry_of.as_ref() {
            let i = self.index(previous)?;
            if self.jobs.get(i).ok_or(Error::InvalidState)?.summary.operation != operation {
                return Err(Error::InvalidState);
            }
        }
        let summary = JobSummary {
            session_id: self.session.clone(),
            job_id: id,
            operation,
            stages: BoundedVec::new(
                operation
                    .layout()
                    .into_iter()
                    .map(|stage| {
                        StageSummary {
                            stage,
                            state: StageState::Pending,
                            reason: None,
                            started_ms: None,
                            ended_ms: None,
                            tools: BoundedVec::default(),
                        }
                    })
                    .collect(),
            )?,
            cancel_requested: false,
            raw_exit: None,
            write_outcome: WriteOutcome::NotStarted,
            artifact_id: None,
            device_id: None,
            retry_of,
            terminal_cause: None,
            final_next: None,
            events_closed: false,
            running_firmware_observed: FirmwareObservation::Unobserved,
            output_incomplete: false,
            output_dropped_chunks: 0,
            output_dropped_bytes: 0,
            anomalies: Anomalies::default(),
            active_setup_step: None,
        };
        let mut job = Job {
            summary,
            records: VecDeque::new(),
            next: 1,
            dropped: 0,
            start: Instant::now(),
            elapsed: 0,
            pending: VecDeque::new(),
            setup,
        };
        if job.setup.is_some() {
            job.project_setup()?;
        }
        job.summary.validate()?;
        let admitted = job.summary.clone();
        if self.jobs.len() == 16 {
            let old = self.jobs.pop_front().ok_or(Error::InvalidState)?;
            if self.tombstones.len() == 16 {
                drop(self.tombstones.pop_front());
            }
            self.tombstones.push_back(old.summary.job_id);
        }
        self.jobs.push_back(job);
        Ok(admitted)
    }

    /// Transitions open non-Setup job `id` at `stage_id` to `state`, attaching optional bounded `reason`.
    /// Returns lookup/Closed/invalid-transition/validation errors atomically. Running requires prior success/skip and
    /// no cancellation; skip/failure/cancel require a reason. Failure/cancel skips later pending stages;
    /// transfer/verification update write evidence, and elapsed timestamps describe software state changes, not
    /// device execution times.
    ///
    /// # Errors
    ///
    /// Rejects missing, closed or Setup jobs, unknown stages and illegal state or reason changes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{
    ///     Error,
    ///     JobId,
    ///     OperationKind,
    ///     ProbeStage,
    ///     SessionId,
    ///     StageId,
    ///     StageState,
    /// };
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     JobStore::transition(
    ///         &mut jobs,
    ///         key,
    ///         StageId::Probe(ProbeStage::DeviceDetection),
    ///         StageState::Succeeded,
    ///         None,
    ///     )
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "cannot succeed before running"
    /// );
    /// ```
    #[inline]
    pub fn transition(
        &mut self,
        id: &JobId,
        stage_id: StageId,
        state: StageState,
        reason: Option<Text<512>>,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            if j.summary.operation == OperationKind::Setup {
                return Err(Error::InvalidState);
            }
            let i = j
                .summary
                .stages
                .iter()
                .position(|entry| entry.stage == stage_id)
                .ok_or(Error::InvalidState)?;
            let old = j.summary.stages.get(i).ok_or(Error::InvalidState)?.state;
            match (old, state) {
                (StageState::Pending, StageState::Running)
                    if !j.summary.cancel_requested
                        && j.summary
                            .stages
                            .get(..i)
                            .ok_or(Error::InvalidState)?
                            .iter()
                            .all(|entry| matches!(entry.state, StageState::Succeeded | StageState::Skipped))
                        && !j.summary.stages.iter().any(|entry| entry.state == StageState::Running) => {}
                (StageState::Running, StageState::Succeeded) => {}
                (StageState::Pending, StageState::Skipped)
                | (StageState::Running, StageState::Failed | StageState::Cancelled)
                    if reason.is_some() => {}
                _ => return Err(Error::InvalidState),
            }
            let elapsed = j.elapsed();
            let mut stages = j.summary.stages.clone().into_vec();
            let (current, later) = stages
                .get_mut(i..)
                .and_then(<[_]>::split_first_mut)
                .ok_or(Error::InvalidState)?;
            current.state = state;
            current.reason = reason;
            if state == StageState::Running {
                current.started_ms = Some(elapsed);
            } else {
                current.ended_ms = Some(elapsed);
            }
            if matches!(state, StageState::Failed | StageState::Cancelled) {
                for entry in later {
                    if entry.state == StageState::Pending {
                        entry.state = StageState::Skipped;
                        entry.reason = Some(Text::new("previous stage interrupted")?);
                        entry.ended_ms = Some(elapsed);
                    }
                }
            }
            j.summary.stages = BoundedVec::new(stages)?;
            match (stage_id, state) {
                (StageId::Firmware(FirmwareStage::Transfer), StageState::Running) => {
                    j.summary.write_outcome = WriteOutcome::InProgress;
                }
                (StageId::Firmware(FirmwareStage::Transfer), StageState::Succeeded) => {
                    j.summary.write_outcome = WriteOutcome::TransferredUnverified;
                }
                (StageId::Firmware(FirmwareStage::Transfer), StageState::Failed | StageState::Cancelled) => {
                    j.summary.write_outcome = WriteOutcome::Unknown;
                }
                (StageId::Firmware(FirmwareStage::Verification), StageState::Succeeded) => {
                    j.summary.write_outcome = WriteOutcome::Verified;
                }
                _ => {}
            }
            Ok(())
        })
    }

    /// Appends sanitized `input` to open `id`, splitting its at-most-1024 UTF-8 bytes to fit actual event envelopes.
    /// Returns lookup/Closed/input/serialization errors atomically; success may evict old events or account
    /// sequence-exhaustion loss instead of emitting records. Caller owns sanitization; timestamps and event level
    /// are assigned here.
    ///
    /// # Errors
    ///
    /// Rejects a missing or closed job, a foreign stage, excessive text or a failed event encoding.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{
    ///     Error,
    ///     JobId,
    ///     OperationKind,
    ///     ProbeStage,
    ///     SessionId,
    ///     Source,
    ///     StageId,
    /// };
    /// use studio_helper::jobs::logs::LogInput;
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     let input = LogInput {
    ///         stage: StageId::Probe(ProbeStage::DeviceDetection),
    ///         source: Source::Internal,
    ///         text: "x".repeat(1025),
    ///         progress: false,
    ///     };
    ///     JobStore::append(&mut jobs, key, input)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::Bounds)),
    ///     "chunk exceeds byte limit"
    /// );
    /// ```
    #[inline]
    pub fn append(
        &mut self,
        id: &JobId,
        input: LogInput,
    ) -> Result<(), Error> {
        let i = self.index(id)?;
        let current = self.jobs.get_mut(i).ok_or(Error::InvalidState)?;
        if current.summary.events_closed {
            return Err(Error::Closed);
        }
        // Prepare only bounded new fragments and summary, never copy retained history.
        let mut delta = Job {
            summary: current.summary.clone(),
            records: VecDeque::new(),
            next: current.next,
            dropped: 0,
            start: current.start,
            elapsed: current.elapsed,
            pending: VecDeque::new(),
            setup: None,
        };
        delta.append(input)?;
        delta.summary.validate()?;
        for event in delta.records {
            if current.records.len() == 1024 && current.records.pop_front().is_some() {
                current.dropped = checked_count(current.dropped, 1, &mut delta.summary.anomalies.counter_overflow);
            }
            current.records.push_back(event);
        }
        current.next = delta.next;
        current.elapsed = delta.elapsed;
        current.summary = delta.summary;
        Ok(())
    }

    /// Queues validated sanitized `input` for open `id`; returns true when retained or false with explicit loss at 256
    /// entries. Returns lookup/Closed/bounds errors without enqueueing. Nonblocking ingress capacity never gates
    /// control operations.
    ///
    /// # Errors
    ///
    /// Rejects a missing or closed job or an invalid input. Queue saturation returns `Ok(false)`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{
    ///     Error,
    ///     JobId,
    ///     OperationKind,
    ///     ProbeStage,
    ///     SessionId,
    ///     Source,
    ///     StageId,
    /// };
    /// use studio_helper::jobs::logs::LogInput;
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     let input = LogInput {
    ///         stage: StageId::Probe(ProbeStage::Prerequisites),
    ///         source: Source::Internal,
    ///         text: "ready".into(),
    ///         progress: false,
    ///     };
    ///     JobStore::enqueue(&mut jobs, key, input)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::Bounds)),
    ///     "wrong operation stage"
    /// );
    /// ```
    #[inline]
    pub fn enqueue(
        &mut self,
        id: &JobId,
        input: LogInput,
    ) -> Result<bool, Error> {
        let i = self.index(id)?;
        let j = self.jobs.get_mut(i).ok_or(Error::InvalidState)?;
        if j.summary.events_closed {
            return Err(Error::Closed);
        }
        j.validate_input(&input)?;
        if j.pending.len() == 256 {
            j.loss(1, u64::try_from(input.text.len()).map_err(|_size| Error::Bounds)?);
            return Ok(false);
        }
        j.pending.push_back(input);
        Ok(true)
    }

    /// Appends queued inputs for open `id` in order; returns lookup/Closed/append errors.
    /// Earlier successful appends remain committed on error, while the failing input and remaining queue stay pending.
    ///
    /// # Errors
    ///
    /// Rejects unavailable or closed jobs. If append fails, earlier events remain and the failing input stays queued.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     JobStore::drain(&mut jobs, &id)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::NotFoundOrUnavailable)),
    ///     "unknown job"
    /// );
    /// ```
    #[inline]
    pub fn drain(
        &mut self,
        id: &JobId,
    ) -> Result<(), Error> {
        let i = self.index(id)?;
        if self.jobs.get(i).ok_or(Error::InvalidState)?.summary.events_closed {
            return Err(Error::Closed);
        }
        while let Some(input) = self.jobs.get(i).ok_or(Error::InvalidState)?.pending.front().cloned() {
            self.append(id, input)?;
            if self
                .jobs
                .get_mut(i)
                .ok_or(Error::InvalidState)?
                .pending
                .pop_front()
                .is_none()
            {
                return Err(Error::InvalidState);
            }
        }
        Ok(())
    }

    /// Returns retained events for `id` selected by `request`: sequences greater than its after cursor, up to its
    /// limit, plus current summary/retention bounds. Does not drain ingress; closed jobs remain readable. Returns
    /// request/lookup/batch errors.
    ///
    /// # Errors
    ///
    /// Rejects invalid request bounds, expired or unknown IDs and invalid resulting batches.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, OperationKind, PollRequest, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     JobStore::poll(&jobs, key, PollRequest { after: 0, limit: 0 })
    /// });
    /// assert!(matches!(result, Err(Error::Bounds)), "empty page limit");
    /// ```
    #[inline]
    pub fn poll(
        &self,
        id: &JobId,
        request: PollRequest,
    ) -> Result<EventBatch, Error> {
        request.validate()?;
        let j = self.jobs.get(self.index(id)?).ok_or(Error::InvalidState)?;
        let batch = EventBatch {
            session_id: self.session.clone(),
            job_id: id.clone(),
            oldest: j.records.front().map_or(j.next, |record| record.sequence),
            next: j.next,
            dropped: j.dropped,
            records: BoundedVec::new(
                j.records
                    .iter()
                    .filter(|record| record.sequence > request.after)
                    .take(usize::from(request.limit))
                    .cloned()
                    .collect(),
            )?,
            summary: j.summary.clone(),
        };
        batch.validate()?;
        Ok(batch)
    }

    /// Latches cancellation for open `id` and stops pending Setup steps; returns lookup/Closed/projection errors
    /// atomically. Does not terminate native processes, finish a running step or close output; the process owner
    /// performs those actions.
    ///
    /// # Errors
    ///
    /// Rejects missing or sealed jobs and invalid projected cancellation state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     JobStore::cancel(&mut jobs, &id)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::NotFoundOrUnavailable)),
    ///     "no such operation"
    /// );
    /// ```
    #[inline]
    pub fn cancel(
        &mut self,
        id: &JobId,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.summary.cancel_requested = true;
            if let Some(setup) = j.setup.as_mut() {
                setup.stop(SetupFailure::Cancelled);
                j.project_setup()?;
            }
            Ok(())
        })
    }

    /// Adds observed sanitized `loss` for open `id`, saturating counters and preserving overflow flags.
    /// Returns lookup/Closed/validation errors atomically; unknowable unread process output is not invented as byte
    /// loss.
    ///
    /// # Errors
    ///
    /// Rejects missing or closed jobs and any invalid updated summary.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, SessionId};
    /// use studio_helper::jobs::ingress::LogLoss;
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let loss = LogLoss {
    ///         chunks: 1,
    ///         bytes: 15,
    ///         counter_overflow: false,
    ///     };
    ///     JobStore::account_log_loss(&mut jobs, &id, loss)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::NotFoundOrUnavailable)),
    ///     "loss requires a current job"
    /// );
    /// ```
    #[inline]
    pub fn account_log_loss(
        &mut self,
        id: &JobId,
        loss: LogLoss,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.loss(loss.chunks, loss.bytes);
            j.summary.anomalies.counter_overflow |= loss.counter_overflow;
            Ok(())
        })
    }

    /// Binds trusted `artifact` and `device` selection to open Flash job `id` once, before transfer.
    /// Returns lookup/Closed/state/validation errors atomically; these identities are history, not fresh device proof.
    ///
    /// # Errors
    ///
    /// Requires a retained open Flash job with no previous binding or started write.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{ArtifactId, DeviceId, Error, JobId, OperationKind, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     let artifact = ArtifactId::new("0".repeat(64))?;
    ///     let device = DeviceId::new("1".repeat(32))?;
    ///     JobStore::bind_flash(&mut jobs, key, artifact, device)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "a scan cannot own a flash binding"
    /// );
    /// ```
    #[inline]
    pub fn bind_flash(
        &mut self,
        id: &JobId,
        artifact: ArtifactId,
        device: DeviceId,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            if j.summary.operation != OperationKind::Flash
                || j.summary.write_outcome != WriteOutcome::NotStarted
                || j.summary.artifact_id.is_some()
                || j.summary.device_id.is_some()
            {
                return Err(Error::InvalidState);
            }
            j.summary.artifact_id = Some(artifact);
            j.summary.device_id = Some(device);
            Ok(())
        })
    }

    /// Latches fatal ownership-cleanup failure for open `id`, OR-ing `output_incomplete` and making an in-progress
    /// write Unknown. Returns lookup/Closed/projection errors atomically. Pending stages stop, but running
    /// ownership remains open until real closure.
    ///
    /// # Errors
    ///
    /// Lookup, closure or projection failure prevents publication of the fatal state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     JobStore::note_cleanup_fatal(&mut jobs, &id, true)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::NotFoundOrUnavailable)),
    ///     "no such operation"
    /// );
    /// ```
    #[inline]
    pub fn note_cleanup_fatal(
        &mut self,
        id: &JobId,
        output_incomplete: bool,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.summary.terminal_cause = Some(TerminalCause::OwnershipCleanupFatal);
            j.summary.output_incomplete |= output_incomplete;
            if j.summary.write_outcome == WriteOutcome::InProgress {
                j.summary.write_outcome = WriteOutcome::Unknown;
            }
            if let Some(setup) = j.setup.as_mut() {
                setup.stop(SetupFailure::OwnershipCleanupFatal);
                j.project_setup()?;
            } else {
                let mut stages = j.summary.stages.clone().into_vec();
                let elapsed = j.elapsed();
                for stage in &mut stages {
                    if stage.state == StageState::Pending {
                        stage.state = StageState::Skipped;
                        stage.reason = Some(Text::new("process ownership cleanup failed")?);
                        stage.ended_ms = Some(elapsed);
                    }
                }
                j.summary.stages = BoundedVec::new(stages)?;
            }
            Ok(())
        })
    }

    /// Seals open `id` with `cause`, trusted producer `closure`, optional published `artifact` and optional validated
    /// raw `exit`. Returns lookup/Closed/invalid-state/validation errors atomically: workers must be joined, tree
    /// empty and ingress drained; success also requires completed stages, no cancellation, a Build artifact or
    /// verified Flash as applicable. Preserves prior cleanup-fatal state, records observed loss and immutable final
    /// sequence, and retires remaining stages. Caller proves closure facts; this pure store neither joins workers
    /// nor establishes running firmware.
    ///
    /// # Errors
    ///
    /// Rejects incomplete closure, unaccounted work, changed artifact identity or inconsistent terminal evidence.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, JobId, OperationKind, SessionId, TerminalCause};
    /// use studio_helper::jobs::store::{JobStore, OutputClosure};
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     let closure = OutputClosure {
    ///         workers_joined: false,
    ///         tree_empty: true,
    ///         output_incomplete: true,
    ///         discarded_chunks: 0,
    ///         discarded_bytes: 0,
    ///     };
    ///     JobStore::finish(&mut jobs, key, TerminalCause::Failed, closure, None, None)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "an unjoined producer blocks sealing"
    /// );
    /// ```
    #[inline]
    pub fn finish(
        &mut self,
        id: &JobId,
        cause: TerminalCause,
        closure: OutputClosure,
        artifact: Option<ArtifactId>,
        exit: Option<RawExit>,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            if !closure.workers_joined || !closure.tree_empty || !j.pending.is_empty() {
                return Err(Error::InvalidState);
            }
            if (j.summary.terminal_cause == Some(TerminalCause::OwnershipCleanupFatal)
                || j.setup
                    .as_ref()
                    .is_some_and(|setup| setup.stop_cause() == Some(SetupFailure::OwnershipCleanupFatal)))
                && cause != TerminalCause::OwnershipCleanupFatal
            {
                return Err(Error::InvalidState);
            }
            if artifact
                .as_ref()
                .is_some_and(|published| j.summary.artifact_id.as_ref().is_some_and(|old| old != published))
            {
                return Err(Error::InvalidState);
            }
            if let Some(setup) = j.setup.as_mut() {
                if cause == TerminalCause::Succeeded && setup.stop_cause().is_some() {
                    return Err(Error::InvalidState);
                }
                if setup.active().is_some() {
                    return Err(Error::InvalidState);
                }
                if cause != TerminalCause::Succeeded {
                    setup.stop(if cause == TerminalCause::Cancelled {
                        SetupFailure::Cancelled
                    } else if cause == TerminalCause::OwnershipCleanupFatal {
                        SetupFailure::OwnershipCleanupFatal
                    } else {
                        SetupFailure::CommandFailed
                    });
                }
                j.project_setup()?;
            }
            if let Some(observed_exit) = exit {
                observed_exit.validate()?;
            }
            if cause == TerminalCause::Succeeded
                && (j.summary.cancel_requested
                    || j.summary.stages.iter().any(|entry| {
                        entry.state != StageState::Succeeded
                            && !(j.summary.operation == OperationKind::Setup && entry.state == StageState::Skipped)
                    })
                    || (j.summary.operation == OperationKind::Build && artifact.is_none())
                    || (j.summary.operation == OperationKind::Flash
                        && j.summary.write_outcome != WriteOutcome::Verified))
            {
                return Err(Error::InvalidState);
            }
            if cause == TerminalCause::Cancelled && !j.summary.cancel_requested {
                return Err(Error::InvalidState);
            }
            let mut stages = j.summary.stages.clone().into_vec();
            let elapsed = j.elapsed();
            for stage in &mut stages {
                match stage.state {
                    StageState::Pending => {
                        stage.state = StageState::Skipped;
                        stage.reason = Some(Text::new("operation interrupted")?);
                    }
                    StageState::Running => {
                        stage.state = if cause == TerminalCause::Cancelled {
                            StageState::Cancelled
                        } else {
                            StageState::Failed
                        };
                        stage.reason = Some(Text::new("operation terminated at producer boundary")?);
                    }
                    StageState::Succeeded | StageState::Skipped | StageState::Failed | StageState::Cancelled => {
                        continue;
                    }
                }
                stage.ended_ms = Some(elapsed);
            }
            if j.summary.write_outcome == WriteOutcome::InProgress {
                j.summary.write_outcome = WriteOutcome::Unknown;
            }
            j.summary.stages = BoundedVec::new(stages)?;
            j.loss(closure.discarded_chunks, closure.discarded_bytes);
            j.summary.output_incomplete |= closure.output_incomplete;
            if artifact.is_some() {
                j.summary.artifact_id = artifact;
            }
            j.summary.raw_exit = exit;
            j.summary.terminal_cause = Some(cause);
            j.summary.final_next = Some(j.next);
            j.summary.events_closed = true;
            Ok(())
        })
    }

    /// Starts expected Setup `step` assigned to `executor` for open `id`; returns lookup/Closed/ledger/projection
    /// errors atomically. Active work, an unacknowledged receipt or a stop latch prevents another step.
    ///
    /// # Errors
    ///
    /// Requires a live Setup job and the exact next assignment in the ledger.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupPlan,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{Error, JobId, SessionId, SetupStage, ToolId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let step = SetupStepId {
    ///         tool: ToolId::Rustup,
    ///         stage: SetupStage::Check,
    ///         command: SetupCommand::Version,
    ///     };
    ///     let executor = SetupExecutor::OriginalOwner;
    ///     let plan = SetupPlan::new(
    ///         vec![SetupAssignment { step, executor }],
    ///         DelegationShape::Cold,
    ///     )?;
    ///     let opened = jobs.start_setup(id, plan, None)?;
    ///     let key = &opened.job_id;
    ///     JobStore::setup_start_next(&mut jobs, key, SetupExecutor::Peer0, step)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "only the assigned executor may act"
    /// );
    /// ```
    #[inline]
    pub fn setup_start_next(
        &mut self,
        id: &JobId,
        executor: SetupExecutor,
        step: SetupStepId,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.setup
                .as_mut()
                .ok_or(Error::InvalidState)?
                .start_next(executor, step)?;
            j.project_setup()
        })
    }

    /// Applies private `frame` from `direction` at lease-relative `now_ms` to open Setup `id` and mutable `peer`.
    /// Returns lookup/Closed/projection errors without committing; transcript rejection instead commits the stop latch
    /// and retired peer then returns that protocol error. Caller must separately verify real pipe/process/Job
    /// ownership.
    ///
    /// # Errors
    ///
    /// Rejects unrelated or closed jobs and invalid frames. A protocol rejection may itself close the peer and update
    /// the ledger.
    ///
    /// # Examples
    ///
    /// Replay a synthetic association in memory without starting any process or granting setup authority.
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     Nonce,
    ///     SetupAction,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupDirection,
    ///     SetupExecutor,
    ///     SetupInputContext,
    ///     SetupLeaseEnvelope,
    ///     SetupLeaseFrame,
    ///     SetupLeaseMessage,
    ///     SetupLeasePeer,
    ///     SetupPeerIdentity,
    ///     SetupPlan,
    ///     SetupRole,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{
    ///     AttemptId,
    ///     Error,
    ///     FileId128,
    ///     JobId,
    ///     SessionId,
    ///     SetupStage,
    ///     Sha256,
    ///     ToolId,
    /// };
    /// use studio_helper::jobs::store::JobStore;
    /// /// Construct synthetic identities for a slot-zero continuation.
    /// ///
    /// /// # Errors
    /// ///
    /// /// Propagates invalid identifier, digest or nonce spelling.
    /// fn association() -> Result<(SetupLeaseEnvelope, SetupPeerIdentity), Error> {
    ///     let digest = Sha256::new("0".repeat(64))?;
    ///     let context = SetupInputContext {
    ///         workspace_sha256: digest.clone(),
    ///         context_sha256: digest.clone(),
    ///         report_sha256: digest.clone(),
    ///         source_sha256: digest.clone(),
    ///         tool_manifest_sha256: digest.clone(),
    ///         compiler_spec_sha256: digest.clone(),
    ///         root_lock_sha256: digest.clone(),
    ///         firmware_lock_sha256: digest.clone(),
    ///         helper_lock_sha256: digest.clone(),
    ///         options_sha256: digest.clone(),
    ///     };
    ///     let owner = SetupPeerIdentity {
    ///         pid: 1,
    ///         creation_filetime_100ns: 100,
    ///         image_sha256: digest.clone(),
    ///         image_volume_serial: 1,
    ///         image_file_id: FileId128::new("a".repeat(32))?,
    ///     };
    ///     let identity = SetupPeerIdentity {
    ///         pid: 2,
    ///         creation_filetime_100ns: 200,
    ///         image_file_id: FileId128::new("b".repeat(32))?,
    ///         ..owner.clone()
    ///     };
    ///     let envelope = SetupLeaseEnvelope {
    ///         schema_version: 1,
    ///         attempt_id: AttemptId::new("c".repeat(32))?,
    ///         action: SetupAction::MissingRequired,
    ///         role: SetupRole::Continuation,
    ///         peer_slot: 0,
    ///         context,
    ///         owner,
    ///         expected_peer_image_sha256: digest,
    ///         nonce: Nonce::new(&"1".repeat(64))?,
    ///     };
    ///     Ok((envelope, identity))
    /// }
    ///
    /// /// Checks the local rejection without contacting an actual setup peer.
    /// ///
    /// /// # Panics
    /// ///
    /// /// Panics if the fixture or expected rejection changes.
    /// fn main() {
    ///     let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///         let mut jobs = JobStore::new(session);
    ///         let id = JobId::new("b".repeat(32))?;
    ///         let step = SetupStepId {
    ///             tool: ToolId::Rustup,
    ///             stage: SetupStage::Check,
    ///             command: SetupCommand::Version,
    ///         };
    ///         let executor = SetupExecutor::Peer0;
    ///         let plan = SetupPlan::new(
    ///             vec![SetupAssignment { step, executor }],
    ///             DelegationShape::Cold,
    ///         )?;
    ///         let opened = jobs.start_setup(id, plan, None)?;
    ///         let key = &opened.job_id;
    ///         let (envelope, identity) = association()?;
    ///         let frame = SetupLeaseFrame {
    ///             schema_version: 1,
    ///             attempt_id: envelope.attempt_id.clone(),
    ///             context_sha256: envelope.context.context_sha256.clone(),
    ///             peer_slot: 0,
    ///             message_no: 1,
    ///             body: SetupLeaseMessage::Hello {
    ///                 nonce: envelope.nonce.clone(),
    ///                 peer: identity.clone(),
    ///             },
    ///         };
    ///         let mut peer = SetupLeasePeer::new(envelope, identity, 0)?;
    ///         jobs.setup_accept(key, &mut peer, SetupDirection::PeerToOwner, &frame, 0)?;
    ///         JobStore::setup_accept(
    ///             &mut jobs,
    ///             key,
    ///             &mut peer,
    ///             SetupDirection::PeerToOwner,
    ///             &frame,
    ///             1,
    ///         )
    ///     });
    ///     assert_eq!(result, Err(Error::Schema), "replayed hello");
    /// }
    /// ```
    #[inline]
    pub fn setup_accept(
        &mut self,
        id: &JobId,
        peer: &mut SetupLeasePeer,
        direction: SetupDirection,
        frame: &SetupLeaseFrame,
        now_ms: u64,
    ) -> Result<(), Error> {
        let mut candidate = peer.clone();
        let mut accepted = Ok(());
        self.change(id, |j| {
            accepted = candidate.accept(direction, frame, now_ms, j.setup.as_mut().ok_or(Error::InvalidState)?);
            j.project_setup()
        })?;
        *peer = candidate;
        accepted
    }

    /// Returns whether `result` matches `peer` association and authoritative Setup ledger for retained `id`.
    /// Returns lookup/non-Setup/schema/state errors without mutation; does not prove output closure or file provenance.
    ///
    /// # Errors
    ///
    /// Rejects a missing Setup ledger or any mismatch between peer, result and assigned work.
    ///
    /// # Examples
    ///
    /// Replay a synthetic association in memory without starting any process or granting setup authority.
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     Nonce,
    ///     SetupAction,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupContinuationResult,
    ///     SetupExecutor,
    ///     SetupFailure,
    ///     SetupInputContext,
    ///     SetupInternalClosure,
    ///     SetupLeaseEnvelope,
    ///     SetupLeasePeer,
    ///     SetupLedger,
    ///     SetupPeerIdentity,
    ///     SetupPlan,
    ///     SetupPublication,
    ///     SetupResultState,
    ///     SetupRole,
    ///     SetupStepId,
    ///     SetupTreeState,
    ///     SetupWorkerState,
    /// };
    /// use dashboard_helper_protocol::{
    ///     AttemptId,
    ///     BoundedVec,
    ///     Error,
    ///     FileId128,
    ///     JobId,
    ///     SessionId,
    ///     SetupStage,
    ///     Sha256,
    ///     ToolId,
    /// };
    /// use studio_helper::jobs::store::JobStore;
    /// /// Construct synthetic identities for a slot-zero continuation.
    /// ///
    /// /// # Errors
    /// ///
    /// /// Propagates invalid identifier, digest or nonce spelling.
    /// fn association() -> Result<(SetupLeaseEnvelope, SetupPeerIdentity), Error> {
    ///     let digest = Sha256::new("0".repeat(64))?;
    ///     let context = SetupInputContext {
    ///         workspace_sha256: digest.clone(),
    ///         context_sha256: digest.clone(),
    ///         report_sha256: digest.clone(),
    ///         source_sha256: digest.clone(),
    ///         tool_manifest_sha256: digest.clone(),
    ///         compiler_spec_sha256: digest.clone(),
    ///         root_lock_sha256: digest.clone(),
    ///         firmware_lock_sha256: digest.clone(),
    ///         helper_lock_sha256: digest.clone(),
    ///         options_sha256: digest.clone(),
    ///     };
    ///     let owner = SetupPeerIdentity {
    ///         pid: 1,
    ///         creation_filetime_100ns: 100,
    ///         image_sha256: digest.clone(),
    ///         image_volume_serial: 1,
    ///         image_file_id: FileId128::new("a".repeat(32))?,
    ///     };
    ///     let identity = SetupPeerIdentity {
    ///         pid: 2,
    ///         creation_filetime_100ns: 200,
    ///         image_file_id: FileId128::new("b".repeat(32))?,
    ///         ..owner.clone()
    ///     };
    ///     let envelope = SetupLeaseEnvelope {
    ///         schema_version: 1,
    ///         attempt_id: AttemptId::new("c".repeat(32))?,
    ///         action: SetupAction::MissingRequired,
    ///         role: SetupRole::Continuation,
    ///         peer_slot: 0,
    ///         context,
    ///         owner,
    ///         expected_peer_image_sha256: digest,
    ///         nonce: Nonce::new(&"1".repeat(64))?,
    ///     };
    ///     Ok((envelope, identity))
    /// }
    ///
    /// /// Checks the local rejection without contacting an actual setup peer.
    /// ///
    /// /// # Panics
    /// ///
    /// /// Panics if the fixture or expected rejection changes.
    /// fn main() {
    ///     let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///         let mut jobs = JobStore::new(session);
    ///         let id = JobId::new("b".repeat(32))?;
    ///         let step = SetupStepId {
    ///             tool: ToolId::Rustup,
    ///             stage: SetupStage::Check,
    ///             command: SetupCommand::Version,
    ///         };
    ///         let executor = SetupExecutor::Peer0;
    ///         let plan = SetupPlan::new(
    ///             vec![SetupAssignment { step, executor }],
    ///             DelegationShape::Cold,
    ///         )?;
    ///         let opened = jobs.start_setup(id, plan.clone(), None)?;
    ///         let key = &opened.job_id;
    ///         jobs.cancel(key)?;
    ///         let (envelope, identity) = association()?;
    ///         let mut ledger = SetupLedger::new(plan);
    ///         ledger.stop(SetupFailure::Cancelled);
    ///         let result = SetupContinuationResult {
    ///             schema_version: 1,
    ///             attempt_id: envelope.attempt_id.clone(),
    ///             action: envelope.action,
    ///             role: envelope.role,
    ///             peer_slot: 1,
    ///             context: envelope.context.clone(),
    ///             native_exe_sha256: None,
    ///             resolved_tools_sha256: None,
    ///             compiler_identity_sha256: None,
    ///             stage_outcomes: ledger.projection(),
    ///             step_outcomes: BoundedVec::new(ledger.assigned_outcomes(SetupExecutor::Peer0))?,
    ///             terminal: SetupResultState::Cancelled,
    ///             failure: Some(SetupFailure::Cancelled),
    ///             publication: SetupPublication::NotPublishable,
    ///             closure: SetupInternalClosure {
    ///                 tree: SetupTreeState::Empty,
    ///                 workers: SetupWorkerState::Joined,
    ///                 output_incomplete: false,
    ///                 observed_discarded_chunks: 0,
    ///                 observed_discarded_bytes: 0,
    ///                 counter_overflow: false,
    ///             },
    ///         };
    ///         let peer = SetupLeasePeer::new(envelope, identity, 0)?;
    ///         JobStore::setup_validate_result(&jobs, key, &peer, &result)
    ///     });
    ///     assert_eq!(result, Err(Error::Schema), "wrong peer slot");
    /// }
    /// ```
    #[inline]
    pub fn setup_validate_result(
        &self,
        id: &JobId,
        peer: &SetupLeasePeer,
        result: &SetupContinuationResult,
    ) -> Result<(), Error> {
        let ledger = self
            .jobs
            .get(self.index(id)?)
            .ok_or(Error::InvalidState)?
            .setup
            .as_ref()
            .ok_or(Error::InvalidState)?;
        peer.validate_result(result, ledger)
    }

    /// Retires `peer` and latches `OwnerLost` in open Setup `id`; returns lookup/Closed/projection errors atomically.
    /// Preserves completed ledger facts and does not claim a running step or native tree has stopped.
    ///
    /// # Errors
    ///
    /// Rejects unknown or sealed jobs, missing Setup state and failed projection.
    ///
    /// # Examples
    ///
    /// Replay a synthetic association in memory without starting any process or granting setup authority.
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     Nonce,
    ///     SetupAction,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupInputContext,
    ///     SetupLeaseEnvelope,
    ///     SetupLeasePeer,
    ///     SetupPeerIdentity,
    ///     SetupPlan,
    ///     SetupRole,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{
    ///     AttemptId,
    ///     Error,
    ///     FileId128,
    ///     JobId,
    ///     SessionId,
    ///     SetupStage,
    ///     Sha256,
    ///     ToolId,
    /// };
    /// use studio_helper::jobs::store::JobStore;
    /// /// Construct synthetic identities for a slot-zero continuation.
    /// ///
    /// /// # Errors
    /// ///
    /// /// Propagates invalid identifier, digest or nonce spelling.
    /// fn association() -> Result<(SetupLeaseEnvelope, SetupPeerIdentity), Error> {
    ///     let digest = Sha256::new("0".repeat(64))?;
    ///     let context = SetupInputContext {
    ///         workspace_sha256: digest.clone(),
    ///         context_sha256: digest.clone(),
    ///         report_sha256: digest.clone(),
    ///         source_sha256: digest.clone(),
    ///         tool_manifest_sha256: digest.clone(),
    ///         compiler_spec_sha256: digest.clone(),
    ///         root_lock_sha256: digest.clone(),
    ///         firmware_lock_sha256: digest.clone(),
    ///         helper_lock_sha256: digest.clone(),
    ///         options_sha256: digest.clone(),
    ///     };
    ///     let owner = SetupPeerIdentity {
    ///         pid: 1,
    ///         creation_filetime_100ns: 100,
    ///         image_sha256: digest.clone(),
    ///         image_volume_serial: 1,
    ///         image_file_id: FileId128::new("a".repeat(32))?,
    ///     };
    ///     let identity = SetupPeerIdentity {
    ///         pid: 2,
    ///         creation_filetime_100ns: 200,
    ///         image_file_id: FileId128::new("b".repeat(32))?,
    ///         ..owner.clone()
    ///     };
    ///     let envelope = SetupLeaseEnvelope {
    ///         schema_version: 1,
    ///         attempt_id: AttemptId::new("c".repeat(32))?,
    ///         action: SetupAction::MissingRequired,
    ///         role: SetupRole::Continuation,
    ///         peer_slot: 0,
    ///         context,
    ///         owner,
    ///         expected_peer_image_sha256: digest,
    ///         nonce: Nonce::new(&"1".repeat(64))?,
    ///     };
    ///     Ok((envelope, identity))
    /// }
    ///
    /// /// Checks the local rejection without contacting an actual setup peer.
    /// ///
    /// /// # Panics
    /// ///
    /// /// Panics if the fixture or expected rejection changes.
    /// fn main() {
    ///     let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///         let mut jobs = JobStore::new(session);
    ///         let id = JobId::new("b".repeat(32))?;
    ///         let step = SetupStepId {
    ///             tool: ToolId::Rustup,
    ///             stage: SetupStage::Check,
    ///             command: SetupCommand::Version,
    ///         };
    ///         let executor = SetupExecutor::Peer0;
    ///         let plan = SetupPlan::new(
    ///             vec![SetupAssignment { step, executor }],
    ///             DelegationShape::Cold,
    ///         )?;
    ///         let opened = jobs.start_setup(id, plan, None)?;
    ///         let key = &opened.job_id;
    ///         let (envelope, identity) = association()?;
    ///         let mut peer = SetupLeasePeer::new(envelope, identity, 0)?;
    ///         let absent = JobId::new("d".repeat(32))?;
    ///         jobs.setup_owner_lost(key, &mut peer)?;
    ///         JobStore::setup_owner_lost(&mut jobs, &absent, &mut peer)
    ///     });
    ///     assert_eq!(
    ///         result,
    ///         Err(Error::NotFoundOrUnavailable),
    ///         "no other ledger to update"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn setup_owner_lost(
        &mut self,
        id: &JobId,
        peer: &mut SetupLeasePeer,
    ) -> Result<(), Error> {
        let mut candidate = peer.clone();
        self.change(id, |j| {
            candidate.owner_lost(j.setup.as_mut().ok_or(Error::InvalidState)?);
            j.project_setup()
        })?;
        *peer = candidate;
        Ok(())
    }

    /// Publishes validated `outcome` for the active step of open Setup `id`; returns lookup/Closed/ledger/projection
    /// errors atomically. A matching success cannot override a stop latch; failure also stops pending steps.
    ///
    /// # Errors
    ///
    /// Requires a live Setup job with a matching admitted step and valid completion.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupPlan,
    ///     SetupStepId,
    ///     SetupStepOutcome,
    /// };
    /// use dashboard_helper_protocol::{Error, JobId, SessionId, SetupStage, StageState, ToolId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let step = SetupStepId {
    ///         tool: ToolId::Rustup,
    ///         stage: SetupStage::Check,
    ///         command: SetupCommand::Version,
    ///     };
    ///     let executor = SetupExecutor::OriginalOwner;
    ///     let plan = SetupPlan::new(
    ///         vec![SetupAssignment { step, executor }],
    ///         DelegationShape::Cold,
    ///     )?;
    ///     let opened = jobs.start_setup(id, plan, None)?;
    ///     let key = &opened.job_id;
    ///     let outcome = SetupStepOutcome {
    ///         step,
    ///         state: StageState::Succeeded,
    ///         failure: None,
    ///         elapsed_ms: 1,
    ///         raw_exit: None,
    ///         output_incomplete: false,
    ///     };
    ///     JobStore::setup_finish_active(&mut jobs, key, outcome)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "no step has started"
    /// );
    /// ```
    #[inline]
    pub fn setup_finish_active(
        &mut self,
        id: &JobId,
        outcome: SetupStepOutcome,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.setup.as_mut().ok_or(Error::InvalidState)?.finish_active(outcome)?;
            j.project_setup()
        })
    }

    /// Marks expected unnecessary `step` for `executor` skipped in open Setup `id`.
    /// Returns lookup/Closed/ledger/projection errors atomically; active work, receipt or stop blocks skipping.
    ///
    /// # Errors
    ///
    /// Requires a live Setup job with a matching skippable assignment.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupPlan,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{Error, JobId, SessionId, SetupStage, ToolId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let step = SetupStepId {
    ///         tool: ToolId::Rustup,
    ///         stage: SetupStage::Check,
    ///         command: SetupCommand::Version,
    ///     };
    ///     let executor = SetupExecutor::OriginalOwner;
    ///     let plan = SetupPlan::new(
    ///         vec![SetupAssignment { step, executor }],
    ///         DelegationShape::Cold,
    ///     )?;
    ///     let opened = jobs.start_setup(id, plan, None)?;
    ///     let key = &opened.job_id;
    ///     JobStore::setup_skip_next(&mut jobs, key, SetupExecutor::Peer0, step)
    /// });
    /// assert!(
    ///     matches!(result, Err(Error::InvalidState)),
    ///     "only the assigned executor may act"
    /// );
    /// ```
    #[inline]
    pub fn setup_skip_next(
        &mut self,
        id: &JobId,
        executor: SetupExecutor,
        step: SetupStepId,
    ) -> Result<(), Error> {
        self.change(id, |j| {
            j.setup
                .as_mut()
                .ok_or(Error::InvalidState)?
                .skip_next_unnecessary(executor, step)?;
            j.project_setup()
        })
    }

    /// Returns clones of up to 16 retained summaries in admission order, including closed jobs; does not drain logs.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{JobId, OperationKind, SessionId};
    /// use studio_helper::jobs::store::JobStore;
    /// let result = SessionId::new("a".repeat(32)).and_then(|session| {
    ///     let mut jobs = JobStore::new(session);
    ///     let id = JobId::new("b".repeat(32))?;
    ///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
    ///     let key = &opened.job_id;
    ///     Ok(JobStore::summaries(&jobs)
    ///         .first()
    ///         .is_some_and(|summary| &summary.job_id == key))
    /// });
    /// assert_eq!(result, Ok(true), "owner retained");
    /// ```
    #[must_use = "inspect the current projections"]
    #[inline]
    pub fn summaries(&self) -> Vec<JobSummary> { self.jobs.iter().map(|j| j.summary.clone()).collect() }
}
impl Job {
    /// Projects authoritative Setup stages/tools into summary, assigning first-observed elapsed timestamps.
    /// Returns missing-ledger/bounded-projection errors; callers use a candidate because local fields may already
    /// change.
    ///
    /// # Errors
    ///
    /// Rejects a missing ledger or a projection outside the protocol bounds.
    ///
    /// The local version step remains projected while cancellation is pending.
    /// See [`setup_step_remains_active_until_real_completion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn project_setup(&mut self) -> Result<(), Error> {
        let elapsed = self.elapsed();
        let ledger = self.setup.as_ref().ok_or(Error::InvalidState)?;
        // Every ledger path is authoritative, including step outcomes and rejected
        // acknowledgements. Reporting this failure does not assert output closure.
        if ledger.stop_cause() == Some(SetupFailure::OwnershipCleanupFatal) {
            self.summary.terminal_cause = Some(TerminalCause::OwnershipCleanupFatal);
        }
        let mut stages = self.summary.stages.clone().into_vec();
        for (entry, projection) in stages.iter_mut().zip(ledger.projection()) {
            entry.state = projection.state;
            entry.reason = if projection.failure.is_some() {
                Some(Text::new("setup interrupted")?)
            } else if projection.state == StageState::Skipped {
                Some(Text::new("not assigned or unnecessary")?)
            } else {
                None
            };
            if entry.state == StageState::Running && entry.started_ms.is_none() {
                entry.started_ms = Some(elapsed);
            }
            if entry.state.terminal() && entry.ended_ms.is_none() {
                entry.ended_ms = Some(elapsed);
            }
            entry.tools = BoundedVec::new(ledger.tool_projection(projection.stage))?;
        }
        self.summary.active_setup_step = ledger.active();
        self.summary.stages = BoundedVec::new(stages)?;
        Ok(())
    }

    /// Returns nondecreasing elapsed milliseconds, retaining the prior value and latching anomalies on invalid
    /// observations.
    ///
    /// Success after sequence exhaustion still obtains a valid completion time.
    /// See [`exhausted_sequence_keeps_mutable_summary_until_real_close`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn elapsed(&mut self) -> u64 {
        self.elapsed = monotonic_elapsed(
            self.elapsed,
            checked_millis(self.start.elapsed().as_millis()),
            &mut self.summary.anomalies.elapsed_anomaly,
        );
        self.elapsed
    }

    /// Adds observed dropped `chunks` and `bytes` to saturating summary counters, latching any overflow.
    ///
    /// At sequence exhaustion one omitted byte increments both loss counters.
    /// See [`exhausted_sequence_keeps_mutable_summary_until_real_close`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn loss(
        &mut self,
        chunks: u64,
        bytes: u64,
    ) {
        self.summary.output_dropped_chunks = checked_count(
            self.summary.output_dropped_chunks,
            chunks,
            &mut self.summary.anomalies.counter_overflow,
        );
        self.summary.output_dropped_bytes = checked_count(
            self.summary.output_dropped_bytes,
            bytes,
            &mut self.summary.anomalies.counter_overflow,
        );
    }

    /// Returns Bounds when `input` exceeds 1024 UTF-8 bytes or names a stage outside this operation's layout.
    /// Successful validation does not sanitize text or require the named stage to be currently running.
    ///
    /// # Errors
    ///
    /// Rejects more than 1024 text bytes or a stage absent from this operation.
    ///
    /// An oversized append cannot modify the previous batch.
    /// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn validate_input(
        &self,
        input: &LogInput,
    ) -> Result<(), Error> {
        if input.text.len() > 1024 || !self.summary.operation.layout().contains(&input.stage) {
            return Err(Error::Bounds);
        }
        Ok(())
    }

    /// Appends `input` as envelope-bounded events, preserving UTF-8 and accounting exhaustion/retention loss.
    /// Returns input/encoding/bounds errors; may mutate this candidate before error, so store callers publish only
    /// after validation.
    ///
    /// # Errors
    ///
    /// Invalid input, event encoding or protocol bounds can interrupt this private candidate. Publish only after
    /// validation.
    ///
    /// Escaped control characters and multibyte scalars reconstruct the original message.
    /// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
    fn append(
        &mut self,
        input: LogInput,
    ) -> Result<(), Error> {
        self.validate_input(&input)?;
        let LogInput {
            stage,
            source,
            text,
            progress,
        } = input;
        // Classify once before splitting a long line. The selected level affects the
        // serialized envelope budget, never stage transitions or tool admission.
        let level = observed_level(source, &text);
        let mut remaining = text.as_str();
        let mut first = true;
        while first || !remaining.is_empty() {
            first = false;
            if self.next == u64::MAX {
                self.summary.anomalies.event_sequence_exhausted = true;
                self.loss(1, u64::try_from(remaining.len()).map_err(|_size| Error::Bounds)?);
                break;
            }
            let utc_ms = utc_millis(SystemTime::now());
            if utc_ms.is_none() {
                self.summary.anomalies.utc_unavailable = UtcAvailability::Unavailable;
            }
            let mut event = Event {
                sequence: self.next,
                utc_ms,
                elapsed_ms: self.elapsed(),
                stage,
                kind: if progress { EventKind::Progress } else { EventKind::Log },
                level,
                source,
                text: Text::new("")?,
                progress: None,
                tool: None,
                setup_step: None,
            };
            // Measure the real envelope once, then count serde_json's string escaping
            // in one scalar pass. Final validation guards against serializer drift.
            let budget = Event::MAX_BYTES
                .checked_sub(encode(&event)?.len())
                .ok_or(Error::Bounds)?;
            let end = json_text_prefix(remaining, budget);
            if end == 0 && !remaining.is_empty() {
                return Err(Error::Bounds);
            }
            let (prefix, tail) = remaining.split_at_checked(end).ok_or(Error::Bounds)?;
            event.text = Text::new(prefix)?;
            event.validate()?;
            self.next = self.next.checked_add(1).ok_or(Error::SequenceExhausted)?;
            if self.next == u64::MAX {
                self.summary.anomalies.event_sequence_exhausted = true;
            }
            if self.records.len() == 1024 && self.records.pop_front().is_some() {
                self.dropped = checked_count(self.dropped, 1, &mut self.summary.anomalies.counter_overflow);
            }
            self.records.push_back(event);
            remaining = tail;
        }
        Ok(())
    }
}
/// Return advisory severity for a framed, bounded `text` record from `source`.
///
/// Stderr also carries ordinary Cargo progress. Only recognize explicit diagnostics,
/// including structured dashboard-tools records. Malformed JSON stays plain text.
///
/// [`advisory_levels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs)
/// checks misleading substrings, split errors and stderr progress.
fn observed_level(
    source: Source,
    text: &str,
) -> Level {
    let line = text.trim_start();
    if source == Source::Internal {
        return match line.split_ascii_whitespace().next() {
            Some("[failed]" | "[incompatible]" | "[unsupported]" | "[missing]" | "ERROR") => Level::Error,
            Some("[unknown]" | "WARN") => Level::Warning,
            _ => Level::Info,
        };
    }
    if line.starts_with('{')
        && let Ok(record) = serde_json::from_str::<serde_json::Value>(line)
    {
        return match record.get("level").and_then(serde_json::Value::as_str) {
            Some("ERROR") => Level::Error,
            Some("WARN") => Level::Warning,
            _ => Level::Info,
        };
    }
    if line.starts_with("error:") || line.starts_with("error[") || line.starts_with("fatal:") {
        Level::Error
    } else if line.starts_with("warning:") || line.starts_with("warning[") {
        Level::Warning
    } else {
        Level::Info
    }
}

/// Returns the UTF-8 prefix length of `text` whose JSON string contents fit `budget` escaped bytes, excluding
/// surrounding quotes.
///
/// Returns zero if no scalar fits; uses `serde_json`'s current escaping for controls, quotes and
/// backslashes.
///
/// A three-byte scalar is retained only when all three bytes fit.
/// See [`escaped_log_round_trip_and_failed_append_are_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
fn json_text_prefix(
    text: &str,
    budget: usize,
) -> usize {
    let mut used = 0_usize;
    let mut end = 0;
    for (offset, scalar) in text.char_indices() {
        let bytes = match scalar {
            '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2,
            '\u{00}'..='\u{1f}' => 6,
            _ => scalar.len_utf8(),
        };
        if bytes > budget.strict_sub(used) {
            break;
        }
        used = used.strict_add(bytes);
        end = offset.strict_add(scalar.len_utf8());
    }
    end
}
/// Returns the sum of `previous` and `delta` saturated at MAX, setting sticky `overflow` only when the exact sum is
/// unrepresentable.
///
/// An additional drop at the maximum saturates without wrapping.
/// See [`checked_drop_count_does_not_wrap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/jobs/ledger.rs).
fn checked_count(
    previous: u64,
    delta: u64,
    overflow: &mut bool,
) -> u64 {
    previous.checked_add(delta).unwrap_or_else(|| {
        *overflow = true;
        u64::MAX
    })
}
/// Internal producer facts; never deserialized from HTTP. The native owner proves
/// process-tree and output closure before sealing an operation.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error, JobId, OperationKind, SessionId, TerminalCause};
/// use studio_helper::jobs::store::{JobStore, OutputClosure};
/// let result = SessionId::new("a".repeat(32)).and_then(|session| {
///     let mut jobs = JobStore::new(session);
///     let id = JobId::new("b".repeat(32))?;
///     let opened = jobs.start(id, OperationKind::DeviceScan, None)?;
///     let key = &opened.job_id;
///     let closure = OutputClosure {
///         workers_joined: false,
///         tree_empty: true,
///         output_incomplete: true,
///         discarded_chunks: 0,
///         discarded_bytes: 0,
///     };
///     JobStore::finish(&mut jobs, key, TerminalCause::Failed, closure, None, None)
/// });
/// assert!(
///     matches!(result, Err(Error::InvalidState)),
///     "an unjoined producer blocks sealing"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct OutputClosure {
    /// Every owned producer/reader worker was joined, not merely signalled.
    pub workers_joined: bool,
    /// Owned process tree was observed empty.
    pub tree_empty: bool,
    /// Output may be incomplete even when no exact discarded count is knowable.
    pub output_incomplete: bool,
    /// Additional known discarded chunks not previously accounted to the job.
    pub discarded_chunks: u64,
    /// Additional known discarded bytes not previously accounted to the job.
    pub discarded_bytes: u64,
}

#[cfg(test)]
/// Sequence and loss-counter boundary tests with control closure independent of event capacity.
mod tests {
    use dashboard_helper_protocol::ProbeStage;

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Round-trip framed records through the bounded producer and consumer.
    ///
    /// # Errors
    /// Return the first unexpected level, fragment or state change.
    #[test]
    fn advisory_levels() -> Result<(), String> {
        let mut store = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        let opened = store.start(id.clone(), OperationKind::Build, None).checked()?;
        let stage = StageId::Firmware(FirmwareStage::Compilation);
        let mut expected = Vec::new();
        for (source, text, level) in [
            (Source::Stderr, "   Compiling test", Level::Info),
            (Source::Stderr, "warning: unresolved", Level::Warning),
            (Source::Stdout, "notice contains error:", Level::Info),
            (Source::Stderr, r#"{"level":"ERROR","tool":"exec"}"#, Level::Error),
            (Source::Stdout, r#"{"message":"ERROR","level":"WARN"}"#, Level::Warning),
            (Source::Stderr, r#"{"level":"ERROR","#, Level::Info),
            (Source::Internal, "[missing] tool", Level::Error),
            (Source::Internal, "[passed] tool: error: old", Level::Info),
            (Source::Internal, "WARN cancelled", Level::Warning),
        ] {
            store
                .append(
                    &id,
                    LogInput {
                        stage,
                        source,
                        text: text.into(),
                        progress: false,
                    },
                )
                .checked()?;
            expected.push(level);
        }
        let long = format!("error[E0123]: {}", "x".repeat(999));
        store
            .append(
                &id,
                LogInput {
                    stage,
                    source: Source::Stderr,
                    text: long.clone(),
                    progress: false,
                },
            )
            .checked()?;
        let batch = store.poll(&id, PollRequest { after: 0, limit: 128 }).checked()?;
        check!(batch.records.len() >= expected.len().saturating_add(2));
        let message = batch
            .records
            .iter()
            .skip(expected.len())
            .map(|entry| entry.text.as_str())
            .collect::<String>();
        check_eq!(message, long);
        expected.resize(batch.records.len(), Level::Error);
        check_eq!(
            batch.records.iter().map(|entry| entry.level).collect::<Vec<_>>(),
            expected
        );
        check_eq!(batch.summary.stages, opened.stages);
        Ok(())
    }
    #[test]
    /// Exhausted event sequences stop emission while stage transitions and proven final closure still work.
    /// Returns unit on exact sequence and immutable closure checks.
    ///
    /// # Errors
    ///
    /// Reports invalid fixture data, a lost final event or incorrect sealing.
    fn exhausted_sequence_keeps_mutable_summary_until_real_close() -> Result<(), String> {
        let mut store = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        check_eq!(
            store
                .start(id.clone(), OperationKind::DeviceScan, None)
                .checked()?
                .job_id,
            id
        );
        store.jobs.front_mut().checked()?.next = u64::MAX - 1;
        let stage = StageId::Probe(ProbeStage::DeviceDetection);
        let input = LogInput {
            stage,
            source: Source::Stdout,
            text: "x".into(),
            progress: false,
        };
        store.append(&id, input.clone()).checked()?;
        store.append(&id, input).checked()?;
        check_eq!(store.jobs.front().checked()?.records.len(), 1);
        check_eq!(store.jobs.front().checked()?.next, u64::MAX);
        check!(!store.summaries().first().checked()?.events_closed);
        store.transition(&id, stage, StageState::Running, None).checked()?;
        store.transition(&id, stage, StageState::Succeeded, None).checked()?;
        store
            .finish(
                &id,
                TerminalCause::Succeeded,
                OutputClosure {
                    workers_joined: true,
                    tree_empty: true,
                    output_incomplete: false,
                    discarded_chunks: 0,
                    discarded_bytes: 0,
                },
                None,
                None,
            )
            .checked()?;
        let batch = store
            .poll(
                &id,
                PollRequest {
                    after: u64::MAX,
                    limit: 128,
                },
            )
            .checked()?;
        check!(batch.records.is_empty());
        check_eq!(batch.summary.final_next, Some(u64::MAX));
        check!(batch.summary.anomalies.event_sequence_exhausted);
        check_eq!(batch.summary.output_dropped_chunks, 1);
        check_eq!(batch.summary.output_dropped_bytes, 1);
        check_eq!(store.cancel(&id), Err(Error::Closed));
        Ok(())
    }
    #[test]
    /// Counter overflow saturates and sets the sticky anomaly rather than wrapping to zero.
    /// Returns unit when saturation is detected and remains visible.
    ///
    /// # Errors
    ///
    /// Reports a wrapped count or cleared overflow flag.
    fn checked_drop_count_does_not_wrap() -> Result<(), String> {
        let mut flag = false;
        check_eq!(checked_count(u64::MAX, 1, &mut flag), u64::MAX);
        check!(flag);
        check_eq!(checked_count(0, 0, &mut flag), 0);
        check!(flag);
        Ok(())
    }
    /// Returns unit after reconstructing quoted controls and multibyte text from validated events.
    ///
    /// # Errors
    ///
    /// Reports split scalars, missing bytes, exposed data in debug output or an incorrectly committed failure.
    #[test]
    fn escaped_log_round_trip_and_failed_append_are_atomic() -> Result<(), String> {
        let mut jobs = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        let opened = jobs.start(id.clone(), OperationKind::DeviceScan, None).checked()?;
        let stage = StageId::Probe(ProbeStage::DeviceDetection);
        let text = "\u{20ac}\\\n\"\u{1f}".repeat(140);
        let input = LogInput {
            stage,
            source: Source::Internal,
            text: text.clone(),
            progress: false,
        };
        jobs.append(&id, input).checked()?;
        let request = PollRequest { after: 0, limit: 128 };
        let batch = jobs.poll(&id, request).checked()?;
        check!(batch.records.len() > 1);
        let mut combined = String::new();
        for event in batch.records.iter() {
            check!(encode(event).checked()?.len() <= Event::MAX_BYTES);
            combined.push_str(event.text.as_str());
        }
        check_eq!(combined, text);
        check_eq!(batch.summary, opened);
        let debug = format!("{jobs:?}");
        check!(debug.contains("jobs_count: 1"));
        check!(!debug.contains(id.as_str()));
        let invalid = LogInput {
            stage,
            source: Source::Internal,
            text: "x".repeat(1025),
            progress: true,
        };
        check_eq!(jobs.append(&id, invalid), Err(Error::Bounds));
        check_eq!(jobs.poll(&id, request).checked()?, batch);
        check_eq!(json_text_prefix("\u{20ac}", 2), 0);
        check_eq!(json_text_prefix("\u{20ac}", 3), 3);
        Ok(())
    }

    /// Returns unit after checking a synthetic local step and the active-work closure barrier.
    ///
    /// # Errors
    ///
    /// Reports any ledger drift, false closure or lost cancellation.
    #[test]
    fn setup_step_remains_active_until_real_completion() -> Result<(), String> {
        use dashboard_helper_protocol::setup::{DelegationShape, SetupAssignment, SetupCommand};
        use dashboard_helper_protocol::{SetupStage, ToolId};
        let step = SetupStepId {
            stage: SetupStage::Check,
            tool: ToolId::Rustup,
            command: SetupCommand::Version,
        };
        let executor = SetupExecutor::OriginalOwner;
        let plan = SetupPlan::new(vec![SetupAssignment { step, executor }], DelegationShape::Cold).checked()?;
        let mut jobs = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let opened = jobs
            .start_setup(JobId::new("b".repeat(32)).checked()?, plan, None)
            .checked()?;
        let id = &opened.job_id;
        jobs.setup_start_next(id, executor, step).checked()?;
        jobs.cancel(id).checked()?;
        let closure = OutputClosure {
            workers_joined: true,
            tree_empty: true,
            output_incomplete: false,
            discarded_chunks: 0,
            discarded_bytes: 0,
        };
        check_eq!(
            jobs.finish(id, TerminalCause::Cancelled, closure, None, None),
            Err(Error::InvalidState)
        );
        check_eq!(jobs.summaries().first().checked()?.active_setup_step, Some(step));
        jobs.setup_finish_active(
            id,
            SetupStepOutcome {
                step,
                state: StageState::Cancelled,
                failure: Some(SetupFailure::Cancelled),
                elapsed_ms: 1,
                output_incomplete: false,
                raw_exit: None,
            },
        )
        .checked()?;
        jobs.finish(id, TerminalCause::Cancelled, closure, None, None)
            .checked()?;
        check!(jobs.summaries().first().checked()?.events_closed);
        Ok(())
    }
}
