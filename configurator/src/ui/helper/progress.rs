//! Present one validated helper snapshot. Stage counts measure outcomes, never estimated work.
use dashboard_configurator::helper_client::JobFeed;
use dashboard_helper_protocol::{
    Event,
    JobList,
    JobSummary,
    OperationKind,
    SessionId,
    StageState,
    StageSummary,
    TerminalCause,
    UtcAvailability,
    Wire as _,
};

/// Keep `feed` through a failed reconnect only if it belongs to the new handshake's `session`.
/// The retained ID carries no request capability or device authority.
pub(super) fn retain_session(
    feed: &mut JobFeed,
    session: &SessionId,
) {
    if feed.summary().is_some_and(|job| job.session_id != *session) {
        *feed = JobFeed::default();
    }
}

/// Return the only open job, otherwise the most recent retained job in producer order.
///
/// # Errors
/// Reject mixed sessions, duplicates and concurrent open entries in `list` before selecting any job.
pub(super) fn resume(list: &JobList) -> Result<Option<&JobSummary>, &'static str> {
    list.validate().map_err(|_invalid| "Invalid helper job list")?;
    let mut active = list.jobs.iter().filter(|job| !job.events_closed);
    let selected = active.next();
    if active.next().is_some() {
        return Err("Helper reported multiple active jobs. Check the helper terminal.");
    }
    Ok(selected.or_else(|| list.jobs.last()))
}

/// Return a human-readable name for `kind`. Device discovery and inspection share a native operation.
pub(super) const fn operation(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Build => "Firmware build",
        OperationKind::Flash => "Flash firmware",
        OperationKind::Setup => "Tool setup",
        OperationKind::PrerequisiteCheck => "Prerequisite check",
        OperationKind::DeviceScan => "Device check",
        OperationKind::Cleanup => "Local cleanup",
    }
}

/// Return whether `feed` has an open operation with no cancellation request or terminal cause.
pub(super) fn cancellable(feed: &JobFeed) -> bool {
    feed.summary()
        .is_some_and(|job| !job.events_closed && job.terminal_cause.is_none() && !job.cancel_requested)
}

/// Return the class for a validated `state`. Status text remains visible without colour.
pub(super) const fn tone(state: StageState) -> &'static str {
    match state {
        StageState::Succeeded => "passed",
        StageState::Cancelled => "cancelled",
        StageState::Skipped => "skipped",
        StageState::Pending => "pending",
        StageState::Running => "running",
        StageState::Failed => "failed",
    }
}

/// Return true once `feed` has consumed all available evidence before the validated
/// `next` cursor and the owner reports fatal cleanup. A failed worker may never seal.
pub(super) fn ownership_fault(
    feed: &JobFeed,
    next: u64,
) -> bool {
    feed.after().saturating_add(1) >= next
        && feed
            .summary()
            .is_some_and(|job| job.terminal_cause == Some(TerminalCause::OwnershipCleanupFatal))
}

/// Return `step` state and duration in milliseconds. Omit timing on `anomaly`, reversed or missing times.
pub(super) fn timing(
    step: &StageSummary,
    anomaly: bool,
) -> String {
    let duration = step
        .started_ms
        .zip(step.ended_ms)
        .and_then(|(start, end)| end.checked_sub(start));
    match duration {
        Some(ms) if !anomaly => format!("{:?} \u{b7} {ms} ms", step.state),
        _ => format!("{:?}", step.state),
    }
}

/// Return the latest time in `job` stages and `feed` events. Local waiting time is excluded.
fn observation(
    feed: &JobFeed,
    job: &JobSummary,
) -> String {
    let last = job
        .stages
        .iter()
        .flat_map(|step| [step.started_ms, step.ended_ms])
        .flatten()
        .chain(feed.events().back().map(|event| event.elapsed_ms))
        .max();
    if job.anomalies.elapsed_anomaly {
        "Timing unreliable".into()
    } else {
        last.map_or_else(|| "Awaiting timing".into(), |ms| format!("Last activity +{ms} ms"))
    }
}

/// Return the phase for `job`. Report completion only when `drained` confirms the last log page.
pub(super) fn phase(
    job: &JobSummary,
    drained: bool,
) -> &'static str {
    if !job.events_closed {
        return if job.terminal_cause == Some(TerminalCause::OwnershipCleanupFatal) {
            "Cleanup unconfirmed"
        } else if job.cancel_requested {
            "Cancelling"
        } else if job.terminal_cause.is_some() {
            "Closing"
        } else if job.stages.iter().any(|step| step.state == StageState::Running) {
            "Running"
        } else if job.stages.iter().all(|step| step.state == StageState::Pending) {
            "Queued"
        } else {
            "Finalizing stage"
        };
    }
    if !drained {
        return "Receiving final logs";
    }
    match job.terminal_cause {
        Some(TerminalCause::Succeeded) => "Succeeded",
        Some(TerminalCause::Failed) => "Failed",
        Some(TerminalCause::Cancelled) => "Cancelled",
        Some(TerminalCause::Deadline) => "Deadline exceeded",
        Some(TerminalCause::OwnershipCleanupFatal) => "Cleanup unconfirmed",
        None => "Outcome unavailable",
    }
}

/// Return the successful stage count for `job`. Stage weights and durations are unknown.
pub(super) fn passed(job: &JobSummary) -> usize {
    job.stages
        .iter()
        .filter(|step| step.state == StageState::Succeeded)
        .count()
}

/// Return `feed` job identity and successful stage count. Mark observations historical unless `connected`.
pub(super) fn headline(
    feed: &JobFeed,
    connected: bool,
) -> String {
    let Some(job) = feed.summary() else {
        return String::new();
    };
    let succeeded = passed(job);
    let prefix = job.job_id.as_str().get(..8).unwrap_or("unknown");
    let status = phase(job, feed.drained());
    let scope = if connected { "" } else { "Last known \u{b7} " };
    format!(
        "{scope}{}  #{prefix}  \u{b7}  {status}  \u{b7}  {succeeded}/{} passed  \u{b7}  {}",
        operation(job.operation),
        job.stages.len(),
        observation(feed, job)
    )
}

/// Return exceptional evidence for `feed` independently of the job result.
/// Producer losses, browser omissions, process exits and clock anomalies have different meanings.
pub(super) fn evidence(feed: &JobFeed) -> String {
    let mut notes = Vec::new();
    if feed.omitted() > 0 {
        notes.push(format!("{} events omitted from history", feed.omitted()));
    }
    if let Some(job) = feed.summary() {
        if job.output_incomplete || job.output_dropped_chunks != 0 || job.output_dropped_bytes != 0 {
            notes.push(format!(
                "Output incomplete (known loss: {} chunk{}, {} byte{})",
                job.output_dropped_chunks,
                if job.output_dropped_chunks == 1 { "" } else { "s" },
                job.output_dropped_bytes,
                if job.output_dropped_bytes == 1 { "" } else { "s" }
            ));
        }
        if job.anomalies.utc_unavailable == UtcAvailability::Unavailable {
            notes.push("UTC unavailable".into());
        }
        if job.anomalies.counter_overflow {
            notes.push("Counters saturated".into());
        }
        if job.anomalies.event_sequence_exhausted {
            notes.push("Event sequence exhausted".into());
        }
        if let Some(exit) = job.raw_exit {
            notes.push(format!(
                "Process exit {} (0x{:08X})",
                exit.interpreted_i32, exit.windows_u32
            ));
        }
    }
    notes.join(" \u{b7} ")
}

/// Return validated `event` metadata for log display and plain-text export.
pub(super) fn metadata(event: &Event) -> String {
    let label = format!(
        "#{} +{} ms  {:?}  {:?}  {:?}  {:?}",
        event.sequence, event.elapsed_ms, event.level, event.stage, event.source, event.kind
    );
    if let Some(progress) = event.progress.as_ref() {
        return format!("{label}  {}/{} {:?}", progress.completed, progress.total, progress.unit);
    }
    label
}

/// Return local log text with job-relative metadata and retained stage reasons.
/// The caller supplies `feed` and current `connected` state. No capabilities or requests are serialized.
pub(super) fn export(
    feed: &JobFeed,
    connected: bool,
) -> String {
    let Some(job) = feed.summary() else {
        return String::new();
    };
    let mut lines = vec![
        headline(feed, connected),
        format!(
            "job={} terminal={:?} closed={} cancellation_requested={} write={:?} retained={} omitted={}",
            job.job_id.as_str(),
            job.terminal_cause,
            job.events_closed,
            job.cancel_requested,
            job.write_outcome,
            feed.events().len(),
            feed.omitted()
        ),
        evidence(feed),
    ];
    lines.extend(job.stages.iter().map(|step| {
        format!(
            "{:?} {} {}",
            step.stage,
            timing(step, job.anomalies.elapsed_anomaly),
            step.reason
                .as_ref()
                .map_or("", |reason| reason.as_str().trim())
                .escape_default()
        )
    }));
    lines.extend(
        feed.events()
            .iter()
            .map(|event| format!("{}  {}", metadata(event), event.text.as_str().escape_default())),
    );
    lines.join("\n")
}
