//! Serialized worker admission and completion. A permit follows the blocking
//! worker even if the initiating HTTP future is cancelled.
use alloc::sync::Arc;
use core::cell::Cell;
use core::panic::AssertUnwindSafe;
use core::sync::atomic::Ordering;
use std::panic::catch_unwind;
use std::sync::MutexGuard;

use dashboard_helper_protocol::{
    CleanupRequest,
    CleanupStage,
    DeviceStatus,
    DeviceSummary,
    Error,
    FirmwareStage,
    FlashRequest,
    JobId,
    JobSummary,
    OperationKind,
    PollRequest,
    ProbeStage,
    ProjectBuildRequest,
    Source,
    StageId,
    StageState,
    TerminalCause,
    Wire as _,
};
use serde_json::Value;
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::{JoinHandle, spawn_blocking};

use super::super::artifacts::{self, Artifact};
use super::super::build_input::{self, AcceptedInput};
use super::super::build_storage::{self, Reservation};
use super::super::diagnostics::summary;
use super::super::process::{self, FailureKind, ProcessContext, ScratchBudget};
use super::super::terminal::Tone;
use super::super::{device_inspection, devices, flash, flash_cleanup, host, prerequisites, random_hex, terminal};
use super::{Inner, State};
use crate::jobs::JobStore;
use crate::jobs::ingress::LogLoss;
use crate::jobs::logs::{LogInput, StreamFramer};

/// Quarantine `state` when worker ownership cannot be proven.
///
/// A poisoned owner is never resumed. Keep independent session status available
/// and record cleanup failure for open jobs only when the owner remains usable.
///
/// A failed join leaves the job visibly incomplete. See
/// [`failed_worker_preserves_visible_ownership_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
fn worker_fault(state: &State) {
    state.fatal.store(true, Ordering::SeqCst);
    terminal::event(true, "worker", "Worker failed; ownership unproven, operations disabled");
    if let Ok(mut inner) = state.inner.lock() {
        for job in inner.jobs.summaries() {
            if !job.events_closed
                && let Err(error) = inner.jobs.note_cleanup_fatal(&job.job_id, true)
            {
                terminal::event(
                    true,
                    job.job_id.as_str(),
                    &format!("Could not record ownership fault: {error}"),
                );
            }
        }
    }
}

/// Return a handle for exclusive `work` on `state`, retaining `permit` through fault reporting.
///
/// Only normal job failures close producers. Unwinding or a failed owner update
/// leaves closure unproven and permanently disables dispatch in this session.
///
/// # Panics
/// Requires a live Tokio runtime for blocking worker creation. The unwind
/// boundary cannot catch process aborts.
///
/// An update failure retains the permit until quarantine is recorded. See
/// [`failed_publication_retains_permit_until_owner_records_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
fn spawn_worker(
    state: &Arc<State>,
    permit: OwnedSemaphorePermit,
    work: impl FnOnce(&State) -> Result<(), Error> + Send + 'static,
) -> JoinHandle<()> {
    let owner = Arc::clone(state);
    spawn_blocking(move || {
        let _active = permit;
        match catch_unwind(AssertUnwindSafe(|| work(&owner))) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                terminal::event(true, "worker", &format!("Could not publish operation state: {error}"));
                worker_fault(&owner);
            }
            Err(_panic) => worker_fault(&owner),
        }
    })
}

/// Install the blocking `work` handle in `inner` before unlocking `state`.
///
/// Return the `admitted` summary whose ID is bound to the worker.
/// Reset cancellation only after job admission. The worker takes `permit`
/// until completion, independently of the initiating HTTP future.
///
/// # Panics
/// Requires an active Tokio runtime for blocking worker creation.
///
/// Even a build that fails its prerequisites has a joinable handle. See
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn install(
    state: &Arc<State>,
    mut inner: MutexGuard<'_, Inner>,
    permit: OwnedSemaphorePermit,
    admitted: JobSummary,
    work: impl FnOnce(Worker<'_>) -> Result<(), Error> + Send + 'static,
) -> JobSummary {
    let id = admitted.job_id.clone();
    terminal::record(
        Tone::Info,
        "job.admitted",
        &format!(
            "job={} operation={:?} stages={}",
            id.as_str(),
            admitted.operation,
            admitted.stages.len()
        ),
    );
    process::reset_cancel();
    inner.worker = Some(spawn_worker(state, permit, move |session| {
        work(Worker::new(session, &id))?;
        // Observation cannot change a completed job or manufacture an ownership fault.
        match owner(session).and_then(|data| current(&data.jobs, &id)) {
            Ok(job) => report_completion(&job),
            Err(error) => terminal::event(true, id.as_str(), &format!("Final summary unavailable: {error}")),
        }
        Ok(())
    }));
    drop(inner);
    admitted
}

/// Publish only typed facts from the completed `job`.
///
/// Never forward tool text,
/// device IDs, paths, request bodies or authorization fields. A failed stage
/// and incomplete output remain distinct even if no event survived retention.
///
/// See [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn report_completion(job: &JobSummary) {
    let last = job.stages.iter().rev().find(|step| step.started_ms.is_some());
    let tone = match job.terminal_cause {
        Some(TerminalCause::Succeeded) if job.events_closed && !job.output_incomplete => Tone::Success,
        Some(TerminalCause::Succeeded | TerminalCause::Cancelled) if job.events_closed => Tone::Warning,
        _ => Tone::Error,
    };
    terminal::record(
        tone,
        "job.outcome",
        &format!(
            "job={} operation={:?} cause={:?} closed={} last_stage={:?} stage_end_ms={:?} write={:?} exit={:?} \
             incomplete={} dropped_chunks={} dropped_bytes={}",
            job.job_id.as_str(),
            job.operation,
            job.terminal_cause,
            job.events_closed,
            last.map(|step| step.stage),
            last.and_then(|step| step.ended_ms),
            job.write_outcome,
            job.raw_exit.as_ref().map(|exit| exit.interpreted_i32),
            job.output_incomplete,
            job.output_dropped_chunks,
            job.output_dropped_bytes
        ),
    );
}

/// Append a UTF-8 prefix of `line` to `bytes` within `limit` minus a 512-byte footer reserve.
/// Return omitted bytes without truncating earlier diagnostics.
///
/// A two-byte scalar cannot be split to fill a one-byte gap. See
/// [`bounded_prefix_reserves_footer_and_validation_space`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
fn retain_diagnostic(
    bytes: &mut Vec<u8>,
    limit: usize,
    line: &str,
) -> usize {
    let available = limit.saturating_sub(512).saturating_sub(bytes.len());
    let end = line.floor_char_boundary(line.len().min(available));
    let (prefix, omitted) = line.split_at(end);
    bytes.extend_from_slice(prefix.as_bytes());
    omitted.len()
}

/// Return the unpoisoned status guard for `state`. Never hold it across a wait.
///
/// A poisoned owner cannot authorize a fresh mutation. See
/// [`poisoned_worker_keeps_session_status_and_refuses_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
///
/// # Errors
/// A poisoned lock rejects both publication and fresh admission.
pub(super) fn owner(state: &State) -> Result<MutexGuard<'_, Inner>, Error> {
    state.inner.lock().map_err(|_poisoned| Error::InvalidState)
}

/// Return the latest job summary for `id` from `store`, including cancellation.
///
/// A failed worker exposes an unclosed summary. See
/// [`failed_worker_preserves_visible_ownership_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
///
/// # Errors
/// Reject missing jobs and malformed event history before publishing completion.
pub(super) fn current(
    store: &JobStore,
    id: &JobId,
) -> Result<JobSummary, Error> {
    Ok(store.poll(id, PollRequest { after: 0, limit: 1 })?.summary)
}

/// Append sanitized prerequisite `report` rows for `id` to `store`.
/// Missing fields use display defaults without conferring readiness.
///
/// Formatting escapes are removed from prerequisite evidence. See
/// [`report_rows_are_sanitized_without_assuming_readiness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
///
/// # Errors
/// Return the first decoder or log error. No incomplete row is treated as evidence of success.
fn log_report(
    store: &mut JobStore,
    id: &JobId,
    report: &Value,
) -> Result<(), Error> {
    let stage = StageId::Probe(ProbeStage::Prerequisites);
    for row in report.get("checks").and_then(Value::as_array).into_iter().flatten() {
        let line = format!(
            "[{}] {}: {}",
            row.get("status").and_then(Value::as_str).unwrap_or("unknown"),
            row.get("id").and_then(Value::as_str).unwrap_or("check"),
            row.get("evidence").and_then(Value::as_str).unwrap_or("")
        );
        let mut framer = StreamFramer::new(&[])?;
        let mut result = Ok(());
        let mut append = |text, progress| {
            if result.is_ok() {
                result = store.append(
                    id,
                    LogInput {
                        stage,
                        source: Source::Internal,
                        text,
                        progress,
                    },
                );
            }
        };
        for chunk in line.as_bytes().chunks(4096) {
            framer.push(chunk, &mut append)?;
        }
        framer.finish(append)?;
        result?;
    }
    Ok(())
}

/// Returns the cause for a failed flash `job` given the last tool `failure`
/// and any stage explicitly `blocked` before dispatch by cancellation.
///
/// A late request cannot turn an actual tool failure into cancellation. See
/// [`cancellation_before_stage_admission_closes_without_starting_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
fn flash_failure(
    job: &JobSummary,
    failure: Option<FailureKind>,
    blocked: Option<FirmwareStage>,
) -> TerminalCause {
    if job.cancel_requested && (failure == Some(FailureKind::Cancelled) || (failure.is_none() && blocked.is_some())) {
        TerminalCause::Cancelled
    } else if failure == Some(FailureKind::Deadline) {
        TerminalCause::Deadline
    } else {
        TerminalCause::Failed
    }
}

/// Borrow the sole admitted session and job while its worker holds the operation permit.
struct Worker<'job> {
    /// Shared state with a short-held status lock.
    state: &'job State,
    /// Exact retained job receiving every update.
    id: &'job JobId,
    /// Worker-local evidence of cancellation rejecting the next pending stage.
    /// No later tool command is permitted after this transition fails.
    blocked: Cell<Option<FirmwareStage>>,
}

impl<'job> Worker<'job> {
    /// Return a worker bound to one `id` and owning `state` before starting work.
    ///
    /// Each operation starts with no earlier cancellation evidence. See
    /// [`cancellation_before_stage_admission_closes_without_starting_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    const fn new(
        state: &'job State,
        id: &'job JobId,
    ) -> Self {
        Self {
            state,
            id,
            blocked: Cell::new(None),
        }
    }

    /// Publish `status` for firmware `stage`. Report a transition only after ledger acceptance.
    ///
    /// A cancelled next stage never starts work. See
    /// [`cancellation_before_stage_admission_closes_without_starting_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    /// # Errors
    /// Return a poisoned owner or rejected state change to stop dispatch before the next stage.
    fn transition(
        &self,
        stage: FirmwareStage,
        status: StageState,
    ) -> Result<(), String> {
        let mut data = owner(self.state).map_err(|error| error.to_string())?;
        let key = StageId::Firmware(stage);
        let result = data.jobs.transition(self.id, key, status, None);
        // Only a cancelled admission of the next *unstarted* stage can skip
        // finalizing a running stage. Keep inspection and rejection atomic.
        if status == StageState::Running && result == Err(Error::InvalidState) {
            let job = current(&data.jobs, self.id).map_err(|error| error.to_string())?;
            if job.cancel_requested
                && !job.events_closed
                && job.terminal_cause.is_none()
                && job
                    .stages
                    .iter()
                    .find(|entry| entry.state != StageState::Succeeded)
                    .is_some_and(|entry| entry.stage == key && entry.state == StageState::Pending)
            {
                self.blocked.set(Some(stage));
                return Err("Cancelled before stage admission".to_owned());
            }
        }
        drop(data);
        result.map_err(|error| error.to_string())?;
        terminal::record(
            Tone::Info,
            "job.stage",
            &format!("job={} stage={stage:?} state={status:?}", self.id.as_str()),
        );
        Ok(())
    }

    /// Try to append sanitized `text` from `stderr` or stdout to `stage` without blocking a pipe.
    /// Count skipped UTF-8 bytes and chunks in `loss` on lock contention or rejected input.
    ///
    /// A busy owner cannot stall child output. See
    /// [`retained_log_separates_busy_stream_from_file_truncation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    fn log(
        &self,
        stage: StageId,
        stderr: bool,
        text: &str,
        loss: &mut LogLoss,
    ) {
        if let Ok(mut data) = self.state.inner.try_lock() {
            match data.jobs.append(
                self.id,
                LogInput {
                    stage,
                    source: if stderr { Source::Stderr } else { Source::Stdout },
                    text: text.into(),
                    progress: false,
                },
            ) {
                Ok(()) => return,
                Err(error) => terminal::event(true, self.id.as_str(), &format!("Log rejected: {error}")),
            }
        }
        let bytes = u64::try_from(text.len())
            .ok()
            .and_then(|length| loss.bytes.checked_add(length));
        let chunks = loss.chunks.checked_add(1);
        loss.counter_overflow |= bytes.is_none() || chunks.is_none();
        loss.bytes = bytes.unwrap_or(u64::MAX);
        loss.chunks = chunks.unwrap_or(u64::MAX);
    }

    /// Run a descriptor scan if `device_scan`, inspecting only the explicit `selected` candidate.
    /// Otherwise cache a prerequisite report. Return after terminal job publication.
    ///
    /// The prerequisite path strips terminal escapes from rows before caching job events. See
    /// [`report_rows_are_sanitized_without_assuming_readiness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    /// # Errors
    /// Return owner or history failures. An unjoined process never yields a closed job.
    fn check(
        &self,
        device_scan: bool,
        selected: Option<&DeviceSummary>,
    ) -> Result<(), Error> {
        let mut process = ProcessContext::default();
        let (stage, mut inner, ready) = if let Some(device) = selected {
            let mut inspection =
                device_inspection::inspect(&mut process, &self.state.repo, &self.state.session, device);
            let mut data = owner(self.state)?;
            if process::cancelled() || current(&data.jobs, self.id)?.cancel_requested {
                inspection.complete = false;
                inspection.facts = None;
                inspection.information_sha256 = None;
                inspection.reason = summary("Inspection cancelled; no device qualification retained");
            }
            let complete = inspection.complete;
            let text = if complete {
                inspection.reason.as_str().to_owned()
            } else {
                format!("WARN {}", inspection.reason.as_str())
            };
            data.inspections.extend([(inspection.device_id.clone(), inspection)]);
            let detection = StageId::Probe(ProbeStage::DeviceDetection);
            data.jobs.append(
                self.id,
                LogInput {
                    stage: detection,
                    source: Source::Internal,
                    text,
                    progress: false,
                },
            )?;
            (detection, data, complete)
        } else if device_scan {
            let scan = devices::scan(&mut process, &self.state.repo, self.state.session.clone());
            let mut data = owner(self.state)?;
            data.inspections.clear();
            let complete = scan.complete;
            let text = format!(
                "{}{} BOOTSEL descriptor candidates. {}",
                if complete { "" } else { "WARN " },
                scan.devices.len(),
                scan.reason.as_str()
            );
            data.devices = scan;
            let detection = StageId::Probe(ProbeStage::DeviceDetection);
            data.jobs.append(
                self.id,
                LogInput {
                    stage: detection,
                    source: Source::Internal,
                    text,
                    progress: false,
                },
            )?;
            (detection, data, complete)
        } else {
            let report = prerequisites::check_with_process(&mut process, &self.state.repo);
            let ready = report.get("ready").and_then(Value::as_bool) == Some(true);
            let mut data = owner(self.state)?;
            log_report(&mut data.jobs, self.id, &report)?;
            data.cached = report;
            (StageId::Probe(ProbeStage::Prerequisites), data, ready)
        };
        if process::cleanup_failed() {
            return Err(Error::InvalidState);
        }
        let (status, cause, reason) = if current(&inner.jobs, self.id)?.cancel_requested {
            (
                StageState::Cancelled,
                TerminalCause::Cancelled,
                Some(summary("Check cancelled; owned probe processes joined")),
            )
        } else if ready {
            (StageState::Succeeded, TerminalCause::Succeeded, None)
        } else {
            (
                StageState::Failed,
                TerminalCause::Failed,
                Some(summary(
                    "Operation incomplete; inspect the cached prerequisite or device report",
                )),
            )
        };
        inner.jobs.transition(self.id, stage, status, reason)?;
        inner.jobs.finish(self.id, cause, process.closure(0, 0), None, None)
    }

    /// Freeze and compile `input` under `process`, updating `stage` before starting new work.
    /// Return the admitted artifact. `reservation` retains partial storage and `log` collects diagnostic bytes.
    ///
    /// Missing tools prevent reserving snapshot storage. See
    /// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    /// # Errors
    /// Return a platform, prerequisite, capture or validation failure. Storage closure belongs to the caller.
    fn compile(
        &self,
        input: &AcceptedInput,
        process: &mut ProcessContext,
        stage: &mut FirmwareStage,
        reservation: &mut Option<Reservation>,
        log: &mut BuildLog,
    ) -> Result<Artifact, String> {
        if !host::host().0 {
            return Err("Unsupported native host".into());
        }
        let converter = artifacts::converter(process, &self.state.repo)?;
        let advance = |step, status| self.transition(step, status);
        advance(*stage, StageState::Succeeded)?;
        *stage = FirmwareStage::Snapshot;
        advance(*stage, StageState::Running)?;
        let reserved = reservation.insert(build_storage::reserve(&self.state.repo)?);
        let frozen = Arc::new(build_input::freeze_at(&self.state.repo, input, reserved.path())?);
        let _budget = ScratchBudget::new(frozen.attempt_root());
        if process::cancelled() {
            return Err("Build cancelled after snapshot".into());
        }
        advance(*stage, StageState::Succeeded)?;
        *stage = FirmwareStage::Compilation;
        advance(*stage, StageState::Running)?;
        let output = build_input::capture(process, &frozen, &mut |stderr, text| {
            log.push(self, *stage, stderr, text);
        })?;
        if output.code != Some(0_i32) {
            return Err("Firmware capture failed; inspect bounded output".into());
        }
        advance(*stage, StageState::Succeeded)?;
        *stage = FirmwareStage::Validation;
        advance(*stage, StageState::Running)?;
        artifacts::admit(
            process,
            frozen,
            input,
            self.state.session.clone(),
            converter,
            &mut |stderr, text| log.push(self, *stage, stderr, text),
        )
    }

    /// Run accepted `input` and return after storage closure and job publication.
    /// Cancellation suppresses publication even if validation completed successfully.
    ///
    /// Failure in prerequisites closes the job without publishing an artifact. See
    /// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    /// # Errors
    /// Report ownership, stage or publication failure. Unproven cleanup leaves the reservation quarantined.
    fn build(
        &self,
        input: &AcceptedInput,
    ) -> Result<(), Error> {
        let mut process = ProcessContext::default();
        let mut stage = FirmwareStage::Prerequisites;
        let mut reservation = None;
        let mut log = BuildLog::default();
        let mut outcome = self.compile(input, &mut process, &mut stage, &mut reservation, &mut log);
        if log.loss.chunks > 0 {
            owner(self.state)?.jobs.account_log_loss(self.id, log.loss)?;
        }
        if let Some(storage) = reservation.as_ref()
            && let Err(error) = storage.write_diagnostics(&log.finalize())
        {
            outcome = Err(format!("Build diagnostics could not be retained: {error}"));
        }
        if process::cancelled() {
            outcome = Err("Cancelled before artifact publication".into());
        }
        if process::cleanup_failed() {
            return Err(Error::InvalidState);
        }
        if let Some(mut slot) = reservation
            && let Err(error) = slot.close(outcome.is_ok(), outcome.as_ref().err().map(String::as_str))
        {
            outcome = Err(format!("Build storage quarantined: {error}"));
        }
        self.publish_build(stage, outcome, &process)
    }

    /// Return success after publishing `outcome` for `stage` once reserved storage closes.
    /// Use the supervised `process` facts when sealing the job.
    ///
    /// # Errors
    /// Report owner, transition or producer failures before exposing any new artifact.
    /// Cancellation between stages skips the pending stage. See
    /// [`cancellation_before_stage_admission_closes_without_starting_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    fn publish_build(
        &self,
        stage: FirmwareStage,
        outcome: Result<Artifact, String>,
        process: &ProcessContext,
    ) -> Result<(), Error> {
        let mut data = owner(self.state)?;
        let cancelled = process::cancelled() || current(&data.jobs, self.id)?.cancel_requested;
        let (status, cause, reason, admitted) = match outcome {
            Ok(artifact) if !cancelled => (StageState::Succeeded, TerminalCause::Succeeded, None, Some(artifact)),
            Ok(_cancelled_artifact) => {
                (
                    StageState::Cancelled,
                    TerminalCause::Cancelled,
                    Some(summary("Cancelled before artifact publication")),
                    None,
                )
            }
            Err(message) => {
                if cancelled {
                    (
                        StageState::Cancelled,
                        TerminalCause::Cancelled,
                        Some(summary(&message)),
                        None,
                    )
                } else {
                    (StageState::Failed, TerminalCause::Failed, Some(summary(&message)), None)
                }
            }
        };
        // The ledger closes pending stages as skipped. Only running stages
        // may transition to Cancelled, including those cancelled mid-command.
        if cause != TerminalCause::Cancelled || self.blocked.get() != Some(stage) {
            data.jobs
                .transition(self.id, StageId::Firmware(stage), status, reason)?;
        }
        let artifact_id = admitted.as_ref().map(|candidate| candidate.summary.artifact_id.clone());
        data.jobs
            .finish(self.id, cause, process.closure(0, 0), artifact_id, None)?;
        if let Some(artifact) = admitted {
            if data.artifacts.len() == 2 {
                drop(data.artifacts.remove(0));
            }
            data.artifacts.push(artifact);
        }
        drop(data);
        Ok(())
    }

    /// Execute `operation` and return after closing the attempt and retiring its inspection proof.
    /// A dispatched transfer defers ordinary cancellation to its command boundary.
    ///
    /// The router refuses an obsolete consent token before this worker can run. See
    /// [`flash_route_requires_w_consent_before_artifact_lookup_or_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    /// # Errors
    /// Return publication or cleanup errors. Partial writes do not authorize a retry.
    fn flash(
        &self,
        operation: &flash::Operation<'_>,
    ) -> Result<(), Error> {
        let mut process = ProcessContext::default();
        let mut lost = LogLoss::default();
        let execution = flash::run(
            &mut process,
            operation,
            &mut |stage, status| self.transition(stage, status),
            &mut |stage, stderr, text| {
                self.log(StageId::Firmware(stage), stderr, text, &mut lost);
            },
        );
        if process::cleanup_failed() {
            return Err(Error::InvalidState);
        }
        let mut data = owner(self.state)?;
        let job = current(&data.jobs, self.id)?;
        let (cause, exit) = match execution {
            Ok(code) => {
                (
                    if job.cancel_requested {
                        TerminalCause::Cancelled
                    } else {
                        TerminalCause::Succeeded
                    },
                    code,
                )
            }
            Err(failure) => {
                if let Some(running) = job.stages.iter().find(|entry| entry.state == StageState::Running) {
                    data.jobs.append(
                        self.id,
                        LogInput {
                            stage: running.stage,
                            source: Source::Internal,
                            text: format!("ERROR {}", summary::<512>(&failure.reason).as_str()),
                            progress: false,
                        },
                    )?;
                }
                let terminal = flash_failure(&job, process.last_failure(), self.blocked.get());
                (terminal, failure.exit)
            }
        };
        drop(data.inspections.remove(&operation.request.device_id));
        if lost.counter_overflow {
            data.jobs.account_log_loss(
                self.id,
                LogLoss {
                    counter_overflow: true,
                    ..LogLoss::default()
                },
            )?;
        }
        data.jobs
            .finish(self.id, cause, process.closure(lost.bytes, lost.chunks), None, exit)
    }

    /// Remove requested local records from `request` in order. `build` selects preflighted build storage.
    /// Return whether cancellation stopped the loop between records.
    ///
    /// An open job prevents the cleanup worker from reaching storage. See
    /// [`build_cleanup_requires_authority_and_a_closed_operation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    /// # Errors
    /// Report protection, preflight, removal or logging errors. Earlier removals remain effective.
    fn remove(
        &self,
        request: &CleanupRequest,
        build: bool,
    ) -> Result<bool, String> {
        let mut prepared = if build {
            let protected =
                super::protected_attempts(&owner(self.state).map_err(|error| error.to_string())?.artifacts)?;
            Some(build_storage::prepare(&self.state.repo, request, &protected)?.into_iter())
        } else {
            None
        };
        for attempt in request.attempts.iter() {
            if process::cancelled() {
                return Ok(true);
            }
            let result = prepared.as_mut().map_or_else(
                || flash_cleanup::remove(&self.state.repo, attempt),
                |batch| {
                    batch
                        .next()
                        .ok_or_else(|| "Missing prepared attempt".to_owned())
                        .and_then(build_storage::Prepared::remove)
                },
            );
            let text = if result.is_ok() {
                format!(
                    "Removed local {} record {}. Device unchanged.",
                    if build { "build storage" } else { "flash" },
                    attempt.as_str()
                )
            } else {
                format!(
                    "ERROR Could not remove record {}; earlier removals are retained.",
                    attempt.as_str()
                )
            };
            owner(self.state)
                .and_then(|mut data| {
                    data.jobs.append(
                        self.id,
                        LogInput {
                            stage: StageId::Cleanup(CleanupStage::Cleanup),
                            source: Source::Internal,
                            text,
                            progress: false,
                        },
                    )
                })
                .map_err(|error| error.to_string())?;
            result?;
        }
        Ok(false)
    }
}

/// Retained diagnostic prefix and independent nonblocking job-stream losses.
#[derive(Default)]
struct BuildLog {
    /// Prefix budgeted separately for compilation and validation.
    bytes: Vec<u8>,
    /// Number of omitted formatted bytes, saturated.
    omitted: u64,
    /// Losses from the live job log, independent of persisted diagnostics.
    loss: LogLoss,
}
impl BuildLog {
    /// Record sanitized `text` from `stderr` or stdout for `stage` and try delivery through `worker`.
    ///
    /// Busy live delivery still preserves the diagnostic prefix. See
    /// [`retained_log_separates_busy_stream_from_file_truncation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    fn push(
        &mut self,
        worker: &Worker<'_>,
        stage: FirmwareStage,
        stderr: bool,
        text: &str,
    ) {
        let stage_id = StageId::Firmware(stage);
        let line = format!("{stage_id:?} {}: {text}\n", if stderr { "stderr" } else { "stdout" });
        let limit = if stage == FirmwareStage::Validation {
            256 * 1024_usize
        } else {
            128 * 1024_usize
        };
        let omitted = retain_diagnostic(&mut self.bytes, limit, &line);
        self.omitted = self.omitted.saturating_add(u64::try_from(omitted).unwrap_or(u64::MAX));
        worker.log(stage_id, stderr, text, &mut self.loss);
    }

    /// Append a truncation notice when needed and return the bytes for one storage publication.
    ///
    /// Truncation preserves a later validation message and a footer. See
    /// [`retained_log_separates_busy_stream_from_file_truncation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
    fn finalize(mut self) -> Vec<u8> {
        if self.omitted > 0 {
            self.bytes.extend_from_slice(
                format!(
                    "\n[Retained log truncated: {} formatted UTF-8 bytes omitted; live job logs have separate \
                     bounds.]\n",
                    self.omitted
                )
                .as_bytes(),
            );
        }
        self.bytes
    }
}
/// Returns the admitted job summary for `state`. Set `device_scan` for descriptors or clear it for prerequisite probes.
///
/// `selected` additionally requests inspection and must be paired with `device_scan` by the private caller.
///
/// An unrecognized selection cannot authorize a probe. See
/// [`device_inspection_requires_cached_selected_id`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Returns admission/selection/job errors before launch; inspection requires an exact cached candidate and clean
/// complete scan. The worker retains its permit after HTTP cancellation, publishes bounded reports and closes only
/// after owned-process cleanup. Cancelled inspection clears facts/digest; a new scan clears all prior inspections.
/// Cleanup failure leaves the job unclosed.
pub(super) async fn start_check(
    state: Arc<State>,
    device_scan: bool,
    selected: Option<DeviceSummary>,
) -> Result<JobSummary, Error> {
    let permit = state.reserve()?;
    let mut inner = idle(&state).await?;
    let id = JobId::new(random_hex::<16>().map_err(|_failure| Error::InvalidState)?)?;
    if let Some(candidate) = selected.as_ref()
        && (!device_scan
            || !inner.devices.complete
            || !inner.devices.devices.iter().any(|device| device == candidate)
            || inner
                .devices
                .devices
                .iter()
                .any(|device| device.status != DeviceStatus::DescriptorOnly))
    {
        return Err(Error::InvalidState);
    }
    let inspection = selected.is_some();
    let operation = if device_scan {
        OperationKind::DeviceScan
    } else {
        OperationKind::PrerequisiteCheck
    };
    let result = inner.jobs.start(id.clone(), operation, None)?;
    let probe = StageId::Probe(if device_scan {
        ProbeStage::DeviceDetection
    } else {
        ProbeStage::Prerequisites
    });
    inner.jobs.transition(&id, probe, StageState::Running, None)?;
    inner.jobs.append(
        &id,
        LogInput {
            stage: probe,
            source: Source::Internal,
            text: if inspection {
                "Inspecting explicitly selected BOOTSEL device; no persistent programming or reboot; transient \
                 interface/XIP changes possible"
            } else if device_scan {
                "Reading BOOTSEL descriptors only; no interface reset, programming or capacity claim"
            } else {
                "Checking installed tools; no installation, build or USB access"
            }
            .into(),
            progress: false,
        },
    )?;
    Ok(install(&state, inner, permit, result, move |worker| {
        worker.check(device_scan, selected.as_ref())
    }))
}
/// Returns a newly admitted Build summary after validating `request` against `state`'s current uploaded
/// project/session.
///
/// A stale upload token is refused before job assignment. See
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Returns Busy/ownership, missing upload, stale/schema or job errors; upload decoding runs off-thread
/// with the permit retained. Worker freezes source, compiles, validates and closes owned storage before publishing one
/// of at most two artifacts. Cancellation suppresses artifact publication; failures retain diagnostics and may
/// quarantine partial storage, never roll back completed filesystem writes. Worker panic/cleanup failure disables
/// further operations without claiming closure.
pub(super) async fn start_build(
    state: Arc<State>,
    request: ProjectBuildRequest,
) -> Result<JobSummary, Error> {
    let admission = state.reserve()?;
    let project = {
        let inner = idle(&state).await?;
        inner
            .project
            .as_ref()
            .map(Arc::clone)
            .ok_or(Error::NotFoundOrUnavailable)?
    };
    let session = state.session.clone();
    let acceptance_request = request.clone();
    let (accepted, permit) = spawn_blocking(move || (project.accepted(&session, &acceptance_request), admission))
        .await
        .map_err(|_failure| Error::InvalidState)?;
    let input = accepted.map_err(|_rejected| Error::Schema)?;
    let mut inner = idle(&state).await?;
    let id = JobId::new(random_hex::<16>().map_err(|_failure| Error::InvalidState)?)?;
    let result = inner.jobs.start(id.clone(), OperationKind::Build, request.retry_of)?;
    let prerequisite = StageId::Firmware(FirmwareStage::Prerequisites);
    inner.jobs.transition(&id, prerequisite, StageState::Running, None)?;
    Ok(install(&state, inner, permit, result, move |worker| {
        worker.build(&input)
    }))
}
/// Returns an admitted Flash summary for explicit `request` against `state`'s retained artifact/device/inspection
/// evidence.
///
/// Board consent is checked before artifact lookup. See
/// [`flash_route_requires_w_consent_before_artifact_lookup_or_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Returns admission, unavailable selection, consent/identity or job errors before launching; worker
/// revalidates before writing. Transfer cancellation is deferred to safe command boundaries; failure may leave
/// programmed flash and never triggers retry. Completed attempts retire device inspection; cleanup-fatal work stays
/// open/quarantined and does not certify firmware execution.
pub(super) async fn start_flash(
    state: Arc<State>,
    request: FlashRequest,
) -> Result<JobSummary, Error> {
    let permit = state.reserve()?;
    let mut inner = idle(&state).await?;
    let artifact = inner
        .artifacts
        .iter()
        .find(|candidate| candidate.summary.artifact_id == request.artifact_id)
        .cloned()
        .ok_or(Error::NotFoundOrUnavailable)?;
    let device = inner
        .devices
        .devices
        .iter()
        .find(|candidate| candidate.device_id == request.device_id)
        .cloned()
        .ok_or(Error::NotFoundOrUnavailable)?;
    let inspection = inner
        .inspections
        .get(&request.device_id)
        .cloned()
        .ok_or(Error::NotFoundOrUnavailable)?;
    flash::admit(&request, &state.session, &artifact, &device, &inspection)?;
    let fresh = JobId::new(random_hex::<16>().map_err(|_failure| Error::InvalidState)?)?;
    let id = inner
        .jobs
        .start(fresh, OperationKind::Flash, request.retry_of.clone())?
        .job_id;
    inner
        .jobs
        .bind_flash(&id, request.artifact_id.clone(), request.device_id.clone())?;
    inner.jobs.transition(
        &id,
        StageId::Firmware(FirmwareStage::Prerequisites),
        StageState::Running,
        None,
    )?;
    let admitted = current(&inner.jobs, &id)?;
    Ok(install(&state, inner, permit, admitted, move |worker| {
        worker.flash(&flash::Operation {
            repo: &worker.state.repo,
            session: &worker.state.session,
            job: worker.id,
            request: &request,
            artifact: &artifact,
            device: &device,
            inspection: &inspection,
        })
    }))
}
/// Returns an admitted cleanup summary for validated `request` in `state`; `build` chooses build attempts, false flash
/// history.
///
/// Even authorized cleanup cannot overlap an open producer. See
/// [`build_cleanup_requires_authority_and_a_closed_operation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Returns activity/ownership/request/job errors before launch. Build cleanup preflights the whole batch and
/// protects held artifacts; flash history validates each attempt when reached. Cancellation is checked between
/// attempts; earlier removals remain on failure.
pub(super) async fn start_cleanup(
    state: Arc<State>,
    request: CleanupRequest,
    build: bool,
) -> Result<JobSummary, Error> {
    let permit = state.reserve()?;
    request.validate()?;
    let mut inner = idle(&state).await?;
    // `JobStore` admission refuses every open job, including stopped-but-unclosed attempts.
    let id = JobId::new(random_hex::<16>().map_err(|_failure| Error::InvalidState)?)?;
    let admitted = inner.jobs.start(id.clone(), OperationKind::Cleanup, None)?;
    let cleanup_stage = StageId::Cleanup(CleanupStage::Cleanup);
    inner.jobs.transition(&id, cleanup_stage, StageState::Running, None)?;
    Ok(install(&state, inner, permit, admitted, move |worker| {
        let removed = worker.remove(&request, build);
        let mut data = owner(worker.state)?;
        let cancelled = current(&data.jobs, worker.id)?.cancel_requested;
        let (status, cause, reason) = match removed {
            Err(error) => (StageState::Failed, TerminalCause::Failed, Some(summary(&error))),
            Ok(stopped) if stopped || cancelled => {
                (
                    StageState::Cancelled,
                    TerminalCause::Cancelled,
                    Some(summary(
                        "Cleanup stopped before the next record; completed removals remain",
                    )),
                )
            }
            Ok(_finished) => (StageState::Succeeded, TerminalCause::Succeeded, None),
        };
        data.jobs.transition(worker.id, cleanup_stage, status, reason)?;
        data.jobs
            .finish(worker.id, cause, ProcessContext::default().closure(0, 0), None, None)
    }))
}
/// Returns `state`'s owner guard after reaping a finished prior worker.
///
/// Reaping a failed worker latches the ownership fault. See
/// [`failed_worker_preserves_visible_ownership_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
///
/// # Errors
/// Returns `Busy` if it still runs, `InvalidState` for
/// shutdown/poison/cleanup/worker faults. `JobStore` separately rejects any unclosed operation under the returned lock.
/// Never awaits with the mutex held; dropping this future while awaiting detaches the finished handle, not native work.
async fn idle(state: &State) -> Result<MutexGuard<'_, Inner>, Error> {
    if state.fatal.load(Ordering::SeqCst) || state.inner.is_poisoned() {
        return Err(Error::InvalidState);
    }
    let completed = {
        let mut inner = owner(state)?;
        if inner.worker.as_ref().is_some_and(|worker| !worker.is_finished()) {
            return Err(Error::Busy);
        }
        inner.worker.take()
    };
    if let Some(previous) = completed
        && let Err(error) = previous.await
    {
        terminal::event(
            true,
            "worker",
            if error.is_panic() {
                "Worker unwound before completing"
            } else {
                "Worker cancelled before completing"
            },
        );
        worker_fault(state);
        return Err(Error::InvalidState);
    }
    let inner = owner(state)?;
    if inner.stopping || state.fatal.load(Ordering::SeqCst) || process::cleanup_failed() {
        return Err(Error::InvalidState);
    }
    Ok(inner)
}

#[cfg(test)]
/// Worker failure visibility, poisoned-owner route rejection and bounded retained-diagnostic regressions.
mod diagnostics_tests {
    use core::str::from_utf8;
    use core::time::Duration;
    use std::env::current_dir;
    use std::panic::resume_unwind;
    use std::thread::yield_now;
    use std::time::Instant;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::json;
    use tokio::task::spawn_blocking;

    use super::super::{AUTHORITY, ORIGINS, dispatch, summary as job_summary};
    use super::{
        Arc,
        BuildLog,
        FirmwareStage,
        JobId,
        JobStore,
        OperationKind,
        Ordering,
        PollRequest,
        State,
        TerminalCause,
        Worker,
        idle,
        log_report,
        owner,
        retain_diagnostic,
        spawn_worker,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// A task-owned unwind payload. Exercise Tokio and mutex poisoning without installing a process-wide panic hook.
    #[derive(Debug)]
    struct WorkerFailure;

    /// A panicked task latches visible ownership failure without claiming event closure or stopping status service.
    ///
    /// # Errors
    /// Return an error if an unjoined worker is treated as a completed producer.
    ///
    /// # Panics
    /// The blocking fixture intentionally unwinds. Tokio reports the payload as a failed join,
    /// which the server must translate into an ownership failure.
    #[tokio::test]
    async fn failed_worker_preserves_visible_ownership_fault() -> Result<(), String> {
        let state = State::new(current_dir().checked()?).checked()?;
        let id = JobId::new("f".repeat(32)).checked()?;
        {
            let mut inner = owner(&state).checked()?;
            check_eq!(
                inner
                    .jobs
                    .start(id.clone(), OperationKind::Build, None)
                    .checked()?
                    .job_id,
                id
            );
            let worker = spawn_blocking(|| resume_unwind(Box::new(WorkerFailure)));
            let start = Instant::now();
            while !worker.is_finished() && start.elapsed() < Duration::from_secs(5) {
                yield_now();
            }
            check!(worker.is_finished(), "blocking task did not unwind in time");
            inner.worker = Some(worker);
        }
        check!(idle(&state).await.is_err());
        let job = job_summary(&state, &id).checked()?;
        check_eq!(job.terminal_cause, Some(TerminalCause::OwnershipCleanupFatal));
        check!(job.output_incomplete);
        check!(!job.events_closed, "unknown ownership must not fabricate closure");
        check!(
            !owner(&state).checked()?.stopping,
            "status service must remain available"
        );
        Ok(())
    }
    /// Owner poisoning preserves independent session status while rejecting stateful reads and mutations.
    ///
    /// # Errors
    /// Return an error for an unpoisoned owner or an incorrect route response.
    ///
    /// # Panics
    /// The worker unwinds while holding its mutex. The supervisor catches the payload
    /// after the guard poisons the mutex, under the Windows test profile with unwinding.
    #[tokio::test]
    async fn poisoned_worker_keeps_session_status_and_refuses_mutation() -> Result<(), String> {
        let state = State::new(current_dir().checked()?).checked()?;
        spawn_worker(&state, state.reserve().checked()?, |worker_state| {
            let _guard = owner(worker_state)?;
            resume_unwind(Box::new(WorkerFailure));
        })
        .await
        .checked()?;
        check!(state.inner.is_poisoned());
        check!(idle(&state).await.is_err());
        for (method, path, expected) in [
            ("GET", "/api/v1/session", StatusCode::OK),
            ("GET", "/api/v1/jobs", StatusCode::SERVICE_UNAVAILABLE),
            ("POST", "/api/v1/devices/refresh", StatusCode::SERVICE_UNAVAILABLE),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header("host", AUTHORITY)
                .header("origin", *ORIGINS.first().checked()?)
                .header("x-studio-capability", &state.capability)
                .body(Body::empty())
                .checked()?;
            check_eq!(dispatch(Arc::clone(&state), request).await.status(), expected);
        }
        Ok(())
    }
    /// Retained logs reserve footer/validation space and never split a UTF-8 scalar at the prefix bound.
    ///
    /// # Errors
    /// Return an error if truncation damages the prefix, UTF-8 or space for later diagnostics.
    #[test]
    fn bounded_prefix_reserves_footer_and_validation_space() -> Result<(), String> {
        let mut bytes = Vec::new();
        check_eq!(retain_diagnostic(&mut bytes, 1024, &"x".repeat(512)), 0);
        check_eq!(retain_diagnostic(&mut bytes, 1024, "overflow"), 8);
        check_eq!(retain_diagnostic(&mut bytes, 2048, "validation failure"), 0);
        check!(from_utf8(&bytes).checked()?.ends_with("validation failure"));
        let mut unicode = vec![b'x'; 511];
        check_eq!(retain_diagnostic(&mut unicode, 1024, "\u{e9}"), 2);
        check_eq!(unicode.len(), 511);
        Ok(())
    }

    /// A worker failing publication keeps its permit while waiting to mark the owner fatal.
    ///
    /// # Errors
    /// Return an error if the worker releases its permit before recording the ownership fault.
    ///
    /// # Panics
    /// Requires a live Tokio test runtime with blocking workers.
    #[tokio::test]
    async fn failed_publication_retains_permit_until_owner_records_fault() -> Result<(), String> {
        let state = State::new(current_dir().checked()?)?;
        let id = JobId::new("e".repeat(32)).checked()?;
        let worker = {
            let mut data = owner(&state).checked()?;
            check_eq!(
                data.jobs
                    .start(id.clone(), OperationKind::Build, None)
                    .checked()?
                    .job_id,
                id
            );
            let running = spawn_worker(&state, state.reserve().checked()?, |_session| {
                Err(super::Error::InvalidState)
            });
            let started = Instant::now();
            while !state.fatal.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(5) {
                yield_now();
            }
            check!(
                state.fatal.load(Ordering::SeqCst),
                "worker must quarantine before waiting for the owner"
            );
            check_eq!(
                state.activity.available_permits(),
                0,
                "fault publication is still in flight"
            );
            check!(data.jobs.summaries().iter().all(|job| !job.events_closed));
            drop(data);
            running
        };
        worker.await.checked()?;
        check_eq!(state.activity.available_permits(), 1, "worker returned its permit");
        check!(state.reserve().is_err(), "the fatal latch must forbid another attempt");
        let fault = job_summary(&state, &id).checked()?;
        check_eq!(fault.terminal_cause, Some(TerminalCause::OwnershipCleanupFatal));
        check!(!fault.events_closed && fault.output_incomplete);
        Ok(())
    }

    /// The persisted diagnostic prefix survives a busy live stream and reserves validation space.
    ///
    /// # Errors
    /// Return incorrect loss totals, premature truncation or duplicate stream delivery.
    #[test]
    fn retained_log_separates_busy_stream_from_file_truncation() -> Result<(), String> {
        let state = State::new(current_dir().checked()?)?;
        let id = JobId::new("d".repeat(32)).checked()?;
        let worker = Worker::new(&state, &id);
        let mut log = BuildLog::default();
        {
            let mut data = owner(&state).checked()?;
            check_eq!(
                data.jobs
                    .start(id.clone(), OperationKind::Build, None)
                    .checked()?
                    .job_id,
                id
            );
            log.push(&worker, FirmwareStage::Compilation, false, "busy");
            drop(data);
            check_eq!(log.loss.bytes, 4);
            check_eq!(log.loss.chunks, 1);
            check_eq!(log.omitted, 0);
        }
        let line = "z".repeat(240);
        for _ in 0_u16..512 {
            log.push(&worker, FirmwareStage::Compilation, false, &line);
        }
        log.push(&worker, FirmwareStage::Validation, true, "last diagnostic");
        check!(log.omitted > 0);
        check_eq!(log.loss.chunks, 1);
        let bytes = log.finalize();
        let retained = from_utf8(&bytes).checked()?;
        check!(retained.contains("stdout: busy"));
        check!(retained.contains("stderr: last diagnostic"));
        check!(retained.contains("[Retained log truncated:"));
        check!(retained.len() <= 256 * 1024_usize);
        let events = owner(&state)
            .checked()?
            .jobs
            .poll(&id, PollRequest { after: 0, limit: 128 })
            .checked()?;
        check!(events.records.iter().all(|event| event.text.as_str() != "busy"));
        Ok(())
    }

    /// Raw prerequisite rows are framed as internal messages and cannot inject terminal escapes.
    ///
    /// # Errors
    /// Return any missing row, unsanitized output or append error.
    #[test]
    fn report_rows_are_sanitized_without_assuming_readiness() -> Result<(), String> {
        let state = State::new(current_dir().checked()?)?;
        let id = JobId::new("b".repeat(32)).checked()?;
        let mut jobs = JobStore::new(state.session.clone());
        check_eq!(
            jobs.start(id.clone(), OperationKind::PrerequisiteCheck, None)
                .checked()?
                .job_id,
            id
        );
        let report = json!({"checks":[{"id":"probe","status":"missing","evidence":"\u{1b}[31mtool"},{}]});
        log_report(&mut jobs, &id, &report).checked()?;
        let events = jobs.poll(&id, PollRequest { after: 0, limit: 128 }).checked()?;
        check_eq!(events.records.first().checked()?.text.as_str(), "[missing] probe: tool");
        check_eq!(events.records.last().checked()?.text.as_str(), "[unknown] check: ");
        check!(!events.summary.events_closed);
        Ok(())
    }

    /// Return success if cancellation between every pair of build and flash stages closes the job.
    ///
    /// # Errors
    /// Require closure, no new running stage and preservation of the last proven write outcome.
    #[test]
    fn cancellation_before_stage_admission_closes_without_starting_work() -> Result<(), String> {
        use dashboard_helper_protocol::{StageId, StageState, WriteOutcome};

        use super::{ProcessContext, flash_failure};
        for operation in [OperationKind::Flash, OperationKind::Build] {
            let stages = operation.layout();
            for (position, step) in stages.iter().enumerate().skip(1) {
                let StageId::Firmware(next) = *step else {
                    return Err("unexpected non-firmware stage".into());
                };
                let state = State::new(current_dir().checked()?)?;
                let id = JobId::new("e".repeat(32)).checked()?;
                let worker = Worker::new(&state, &id);
                {
                    let mut data = owner(&state).checked()?;
                    check_eq!(data.jobs.start(id.clone(), operation, None).checked()?.job_id, id);
                    for &prior in stages.get(..position).checked()? {
                        data.jobs.transition(&id, prior, StageState::Running, None).checked()?;
                        data.jobs
                            .transition(&id, prior, StageState::Succeeded, None)
                            .checked()?;
                    }
                    data.jobs.cancel(&id).checked()?;
                }
                check!(worker.transition(next, StageState::Running).is_err());
                check_eq!(worker.blocked.get(), Some(next));
                let process = ProcessContext::default();
                if operation == OperationKind::Build {
                    worker
                        .publish_build(next, Err("no dispatch".into()), &process)
                        .checked()?;
                } else {
                    let job = job_summary(&state, &id).checked()?;
                    let cause = flash_failure(&job, process.last_failure(), worker.blocked.get());
                    check_eq!(cause, TerminalCause::Cancelled);
                    check_eq!(flash_failure(&job, None, None), TerminalCause::Failed);
                    check_eq!(
                        flash_failure(&job, Some(super::FailureKind::Io), None),
                        TerminalCause::Failed
                    );
                    check_eq!(
                        flash_failure(&job, Some(super::FailureKind::Deadline), None),
                        TerminalCause::Deadline
                    );
                    owner(&state)
                        .checked()?
                        .jobs
                        .finish(&id, cause, process.closure(0, 0), None, None)
                        .checked()?;
                }
                let done = job_summary(&state, &id).checked()?;
                check!(done.events_closed && done.cancel_requested);
                check_eq!(done.terminal_cause, Some(TerminalCause::Cancelled));
                check!(
                    done.stages
                        .iter()
                        .skip(position)
                        .all(|entry| entry.state == StageState::Skipped && entry.started_ms.is_none())
                );
                let expected = match next {
                    FirmwareStage::Verification => WriteOutcome::TransferredUnverified,
                    FirmwareStage::Reboot => WriteOutcome::Verified,
                    FirmwareStage::Prerequisites
                    | FirmwareStage::Snapshot
                    | FirmwareStage::Compilation
                    | FirmwareStage::Validation
                    | FirmwareStage::DeviceSelection
                    | FirmwareStage::Transfer => WriteOutcome::NotStarted,
                };
                check_eq!(done.write_outcome, expected);
                check!(state.reserve().is_ok());
            }
        }
        Ok(())
    }
}
