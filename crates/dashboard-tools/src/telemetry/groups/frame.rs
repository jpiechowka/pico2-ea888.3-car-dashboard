//! Validate software-completion windows, preceding frame continuity and lifetime input counters.
use super::{Frame, FrameHeader, Group, Histogram};

/// Return software completions per second for `frames` over positive `elapsed_us` microseconds.
/// Scale the rational number in u128 before rounding once to binary64, even for durations above 2^53.
///
/// A duration beyond exact binary64 integer precision still needs one correctly rounded completion rate. See
/// [`largest_frame_bins_and_exact_rate_rounding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject zero duration or an unrepresentable scale. Admitted nonempty windows range from one event over
/// `u64::MAX` microseconds to `u32::MAX` events over 30 seconds and always have a normal finite result.
fn rate(
    frames: u32,
    elapsed_us: u64,
) -> Result<f64, &'static str> {
    if elapsed_us == 0 {
        return Err("invalid frame window duration");
    }
    if frames == 0 {
        return Ok(0.0);
    }
    let numerator = u128::from(frames)
        .checked_mul(1_000_000)
        .ok_or("rate numerator overflow")?;
    let denominator = u128::from(elapsed_us);
    let mut shift = denominator
        .ilog2()
        .checked_add(52)
        .and_then(|bits| bits.checked_sub(numerator.ilog2()))
        .ok_or("invalid rate scale")?;
    let mut scaled = numerator.checked_shl(shift).ok_or("rate scale overflow")?;
    if scaled < denominator.checked_shl(52).ok_or("rate normalization overflow")? {
        shift = shift.checked_add(1).ok_or("rate exponent overflow")?;
        scaled = scaled.checked_mul(2).ok_or("rate normalization overflow")?;
    }
    let whole = scaled.checked_div(denominator).ok_or("invalid duration")?;
    let twice_remainder = scaled
        .checked_rem(denominator)
        .and_then(|rest| rest.checked_mul(2))
        .ok_or("invalid duration")?;
    let round_up = twice_remainder > denominator || (twice_remainder == denominator && !whole.is_multiple_of(2));
    let significand = u64::try_from(whole)
        .map_err(|_overflow| "invalid rate significand")?
        .checked_add(u64::from(round_up))
        .ok_or("invalid rate rounding")?;
    // Include the leading significand bit in the addition, so an exact carry renormalizes the exponent.
    let exponent = 1074_u64
        .checked_sub(u64::from(shift))
        .and_then(|value| value.checked_shl(52))
        .ok_or("invalid rate exponent")?;
    Ok(f64::from_bits(exponent.checked_add(significand).ok_or("invalid rate")?))
}

/// Check sample counts for the nine ordered `metrics` of a `frames`-completion window.
///
/// A first completion after idle windows has different predecessor evidence from a completion after a lost
/// report. See
/// [`first_completion_after_idle_or_lost_windows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// `prior_frame` proves a predecessor, while `continuous` excludes lost earlier windows.
/// Return success for consistent sample populations.
///
/// # Errors
/// Reject missing rows, impossible counts or inconsistent predecessor and input batches.
fn samples(
    metrics: &[Histogram],
    frames: u64,
    prior_frame: bool,
    continuous: bool,
) -> Result<(), &'static str> {
    if metrics.iter().any(|metric| metric.count() > frames) {
        return Err("too many metric samples");
    }
    let count = |index: usize| {
        metrics
            .get(index)
            .copied()
            .map(Histogram::count)
            .ok_or("missing or unknown metrics")
    };
    for key in 1_usize..=4 {
        if count(key)? != frames {
            return Err("missing per-frame samples");
        }
    }
    let intervals = count(0)?;
    if intervals != count(8)? || count(6)? != count(7)? {
        return Err("mismatched interval/overlap or input batch counts");
    }
    let first = frames.saturating_sub(1);
    if prior_frame || continuous {
        let expected = if prior_frame { frames } else { first };
        if intervals != expected {
            return Err("missing or fabricated preceding frame interval");
        }
        return Ok(());
    }
    if intervals != first && intervals != frames {
        return Err("too many missing frame intervals");
    }
    Ok(())
}

/// Validate a closed frame `group` with `header` against accepted `history`, returning a correlated report.
/// `prior_frame` tracks any earlier accepted nonempty window, even across intervening gaps.
///
/// A first completion after idle windows has different predecessor evidence from a completion after a lost
/// report. See
/// [`first_completion_after_idle_or_lost_windows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject invalid metrics, duration, payload, cycles, sequence continuity or input counter regressions.
pub(super) fn validate(
    group: Group,
    header: FrameHeader,
    history: &[Frame],
    prior_frame: bool,
) -> Result<Frame, &'static str> {
    if group.metrics.keys().copied().ne(0_u64..9) {
        return Err("missing or unknown metrics");
    }
    let elapsed = header
        .end_us
        .checked_sub(header.start_us)
        .filter(|&span| span >= 30_000_000)
        .ok_or("invalid frame window duration")?;
    let frames = u32::try_from(header.frames).map_err(|_overflow| "invalid completed frame count or payload")?;
    let minimum = header.frames.checked_mul(2).ok_or("payload lower bound overflow")?;
    let maximum = header
        .frames
        .checked_mul(153_600)
        .ok_or("payload upper bound overflow")?;
    if !header.payload_bytes.is_multiple_of(2) || !(minimum..=maximum).contains(&header.payload_bytes) {
        return Err("invalid completed frame count or payload");
    }
    if frames == 0 && header.active_cycles != Some(0) {
        return Err("cycles without a completed frame");
    }
    let inputs = group.inputs.ok_or("missing input counters")?;
    let metrics: Vec<_> = group.metrics.into_values().collect();
    let continuous = u64::try_from(history.len())
        .map_err(|_overflow| "too many reports")?
        .checked_add(1)
        == Some(header.sequence);
    samples(&metrics, header.frames, prior_frame, continuous)?;
    if let Some(previous) = history.last() {
        let prior = previous.header;
        if header.start_us < prior.end_us {
            return Err("overlapping or regressed frame windows");
        }
        if prior.sequence.checked_add(1) == Some(header.sequence) && header.start_us != prior.end_us {
            return Err("contiguous sequence has a time gap");
        }
        if inputs.iter().zip(previous.inputs).any(|(&current, old)| current < old) {
            return Err("input counters regressed");
        }
    }
    Ok(Frame {
        header,
        inputs,
        metrics,
        accepted_completion_rate_hz: rate(frames, elapsed)?,
    })
}
