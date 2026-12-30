//! Correlate cumulative reply histograms with independently saturating CAN counters.
use super::{Diagnostic, DiagnosticHeader, Group, Histogram, PIDS};

/// Verify eight lifetime `counters` in PID1 order and their correlated `metric` in milliseconds.
/// Return success when the correlations hold.
///
/// Contradictory terminal outcomes cannot enter accepted diagnostic history. See
/// [`impossible_diagnostic_states`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject excess counts, impossible outcomes and missing or surplus timing samples.
fn counters_match(
    counters: [u64; 8],
    metric: Histogram,
) -> Result<(), &'static str> {
    let maximum = u64::from(u32::MAX);
    if counters.iter().any(|&count| count > maximum) {
        return Err("PID counter out of range");
    }
    let [
        requested,
        sent,
        completed,
        negative,
        timeouts,
        malformed,
        abandoned,
        faults,
    ] = counters;
    if sent > requested || faults > abandoned {
        return Err("impossible PID counts");
    }
    let replies = completed.checked_add(negative).ok_or("PID reply count overflow")?;
    let outcomes = replies
        .checked_add(timeouts)
        .and_then(|count| count.checked_add(malformed))
        .and_then(|count| count.checked_add(abandoned))
        .ok_or("PID outcome count overflow")?;
    if outcomes.min(maximum) > requested {
        return Err("outcomes exceed requests");
    }
    if replies.min(maximum) > sent {
        return Err("reply without a transmitted request");
    }
    metric.replies(replies, completed == maximum || negative == maximum)
}

/// Validate a closed diagnostic `group` with `header` against the last accepted `previous` snapshot.
/// Return the validated snapshot.
///
/// Contradictory terminal outcomes cannot enter accepted diagnostic history. See
/// [`impossible_diagnostic_states`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject incomplete PID sets, implausible outcomes or clocks, regressed counters and inconsistent histograms.
pub(super) fn validate(
    group: Group,
    header: DiagnosticHeader,
    previous: Option<&Diagnostic>,
) -> Result<Diagnostic, &'static str> {
    if group.metrics.keys().copied().ne(PIDS) {
        return Err("missing or unknown metrics");
    }
    if !(0x7E8..=0x7EF).contains(&header.ecu) || header.epoch == 0 || header.session_ms > header.published_ms {
        return Err("invalid ECU, epoch or diagnostic clock");
    }
    if group.pids.keys().copied().ne(PIDS) {
        return Err("missing or unknown PID counters");
    }
    for (pid, counters) in &group.pids {
        let metric = *group.metrics.get(pid).ok_or("missing or unknown metrics")?;
        counters_match(*counters, metric)?;
        if let Some(prior) = previous {
            let old = prior.pids.get(pid).ok_or("missing prior PID")?;
            if counters
                .iter()
                .zip(old)
                .any(|(new, previous_count)| new < previous_count)
            {
                return Err("PID counters regressed");
            }
            metric.growth(*prior.metrics.get(pid).ok_or("missing prior histogram")?)?;
        }
    }
    if let Some(prior) = previous
        && (header.ecu != prior.header.ecu
            || header.epoch < prior.header.epoch
            || header.session_ms < prior.header.session_ms
            || header.published_ms < prior.header.published_ms)
    {
        return Err("diagnostic identity or clock regressed");
    }
    Ok(Diagnostic {
        header,
        pids: group.pids,
        metrics: group.metrics,
    })
}
