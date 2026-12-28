//! Versioned records for nonblocking RTT adapters. Every row carries its snapshot identity.
//! A collector must reject incomplete groups and report sequence gaps.
//!
//! Callbacks own transport/delimiters; these formatters neither detect drops nor enforce nonblocking I/O.
use core::fmt::{self, Write as _};

use crate::diagnostics::polling::Telemetry;
use crate::display::window::WindowReport;
use crate::metrics::{Bounds, Distribution};

// Even fourteen maximum-width u64 decimal fields fit in this fixed buffer.
/// Formats `arguments` into at most 320 stack bytes, then borrows the completed
/// line to `emit` without a newline. Returns formatting failure before emitting
/// this line.
///
/// A 321-byte line fails without invoking the callback. See
/// [`exact_metric_count_and_no_partial_line_on_overflow`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/telemetry_protocol.rs).
///
/// # Errors
/// Formatting failure prevents this callback. Transport loss is outside its return contract.
fn emit_line(
    emit: &mut impl FnMut(&str),
    arguments: fmt::Arguments<'_>,
) -> fmt::Result {
    let mut line = heapless::String::<320>::new();
    line.write_fmt(arguments)?;
    emit(line.as_str());
    Ok(())
}

/// Emits the coherent frame window `value` through `emit`: FRAME2, INPUT1,
/// nine indexed METRIC1 rows and END1. Times/distributions are microseconds.
///
/// Active CPU cycles remain `na` when unavailable. `emit` must consume/copy each
/// borrowed line and supply framing. Returns formatting success or an error
/// after any previously emitted rows; group delivery is not atomic or acknowledged.
///
/// # Errors
/// Returns a formatting or metric-index error after any earlier callbacks.
/// Nine metrics fit one byte. Even fourteen 20-digit values and the
/// longest header plus separators fit the 320-byte line, so current
/// reports cannot exhaust either limit. The callback has no error channel.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::window::{FrameWindow, WINDOW_US};
/// use dashboard_core::input_trace::InputCounters;
/// use dashboard_core::telemetry_protocol::frames;
/// let mut window = FrameWindow::new(0);
/// let result = window.report(WINDOW_US, InputCounters::ZERO);
/// assert!(matches!(result, Ok(Some(_))), "idle window");
/// if let Ok(Some(report)) = result {
///     let mut end = false;
///     let emitted = frames(report, |line| end = line == "END1,0,1");
///     assert_eq!(emitted, Ok(()), "all rows fit");
///     assert!(end, "sequence 1 closed the group");
/// }
/// ```
#[inline]
pub fn frames<Emit>(
    value: WindowReport,
    mut emit: Emit,
) -> fmt::Result
where
    Emit: FnMut(&str),
{
    let sequence = value.sequence;
    emit_line(
        &mut emit,
        format_args!(
            "FRAME2,{},{},{},{},{},{},{}",
            value.sequence,
            value.start_us,
            value.end_us,
            value.frames,
            value.payload_bytes,
            OptionalCycles(value.active_cycles),
            value.rejected
        ),
    )?;
    let inputs = value.inputs;
    emit_line(
        &mut emit,
        format_args!(
            "INPUT1,{},{},{},{},{},{},{},{}",
            value.sequence,
            inputs.ignored_events,
            inputs.no_damage_events,
            inputs.obscured_events,
            inputs.invalid,
            inputs.maintenance_gaps,
            inputs.encoder_dropped,
            inputs.encoder_discarded
        ),
    )?;
    for (index, observation) in value.metrics.into_iter().enumerate() {
        let metric = u8::try_from(index).map_err(|_overflow| fmt::Error)?;
        distribution(sequence, 0, metric, observation, &mut emit)?;
    }
    emit_line(&mut emit, format_args!("END1,0,{}", value.sequence))
}

/// Decimal cycle count preserving unavailable observations as the literal `na`.
struct OptionalCycles(
    /// Observed active cycles, including valid zero, or unavailable clock evidence.
    Option<u64>,
);
impl fmt::Display for OptionalCycles {
    /// Writes decimal cycles or `na` to `f`; returns the formatter's write result.
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("na"),
        }
    }
}

/// Emits `value` as one METRIC1 row via `emit`, using caller-issued `sequence`,
/// group `kind` (0 frame, 1 diagnostic) and `metric` (frame index or PID).
///
/// Units belong to that metric. Missing extrema/bounds encode zero and require
/// the sample count to distinguish empty state. Returns formatting success/error;
/// the borrowed callback line has no newline or delivery acknowledgment.
///
/// An idle frame window still emits nine metric rows. See
/// [`exact_metric_count_and_no_partial_line_on_overflow`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/telemetry_protocol.rs).
///
/// # Errors
/// Reports a formatting failure before delivery of this metric.
fn distribution(
    sequence: u64,
    kind: u8,
    metric: u8,
    value: Distribution,
    emit: &mut impl FnMut(&str),
) -> fmt::Result {
    let lower = |bounds: Option<Bounds>| bounds.map_or(0, |range| range.lower);
    let upper = |bounds: Option<Bounds>| bounds.map_or(0, |range| range.upper);
    emit_line(
        emit,
        format_args!(
            "METRIC1,{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            kind,
            sequence,
            metric,
            value.samples,
            value.overflow,
            value.rejected,
            value.min.unwrap_or(0),
            value.max.unwrap_or(0),
            lower(value.p50),
            upper(value.p50),
            lower(value.p95),
            upper(value.p95),
            lower(value.p99),
            upper(value.p99)
        ),
    )
}

/// Emits diagnostic snapshot `value` under caller-issued `sequence` through
/// `emit`: DIAG1, each PID1/METRIC1 pair, then END1. `published_ms` is the
/// publication clock in milliseconds.
///
/// Publication time is not checked against snapshot time. Reply distributions use milliseconds. Returns formatting
/// success/error, retaining already emitted rows on error; callback transport
/// drops are unobservable and each borrowed line requires caller framing.
///
/// # Errors
/// Returns a formatting error after any earlier callbacks. The longest
/// line has fourteen fields of at most 20 digits, 14 commas and seven
/// tag bytes, within 320 bytes. Callback loss is not reported.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::session::Session;
/// use dashboard_core::telemetry_protocol::diagnostics;
/// let session = Session::new(0x7E8, 1);
/// assert!(session.is_ok(), "valid responder");
/// if let Ok(owner) = session {
///     let mut closed = false;
///     let emitted = diagnostics(u64::MAX, u64::MAX, owner.telemetry(), |line| {
///         closed = line == "END1,1,18446744073709551615";
///     });
///     assert_eq!(emitted, Ok(()), "largest sequence fits");
///     assert!(closed, "full sequence retained");
/// }
/// ```
#[inline]
pub fn diagnostics<Emit>(
    sequence: u64,
    published_ms: u64,
    value: Telemetry,
    mut emit: Emit,
) -> fmt::Result
where
    Emit: FnMut(&str),
{
    emit_line(
        &mut emit,
        format_args!(
            "DIAG1,{},{},{},{},{}",
            sequence, value.ecu, value.epoch, value.at_ms, published_ms
        ),
    )?;
    for channel in value.channels {
        let counts = channel.counters;
        emit_line(
            &mut emit,
            format_args!(
                "PID1,{},{},{},{},{},{},{},{},{},{}",
                sequence,
                channel.pid,
                counts.requested,
                counts.transmitted,
                counts.completed,
                counts.negative,
                counts.timeouts,
                counts.malformed,
                counts.abandoned,
                counts.transport_faults
            ),
        )?;
        distribution(sequence, 1, channel.pid, channel.reply_ms, &mut emit)?;
    }
    emit_line(&mut emit, format_args!("END1,1,{sequence}"))
}

#[cfg(test)]
/// Line and group boundaries for offline telemetry adapters.
mod tests {
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check_eq};
    use crate::display::window::{FrameWindow, WINDOW_US};
    use crate::input_trace::InputCounters;
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;

    /// A zero-frame window still emits all nine rows. Oversized lines emit no prefix.
    ///
    /// # Errors
    /// Returns a mismatch for missing metric groups or partial callback delivery on overflow.
    #[test]
    fn exact_metric_count_and_no_partial_line_on_overflow() -> Result<(), Message> {
        let mut window = FrameWindow::new(0);
        let report = window.report(WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        let mut metrics = 0_u8;
        frames(report, |line| {
            if line.starts_with("METRIC1,0,1,") {
                metrics = metrics.saturating_add(1);
            }
        })
        .checked()?;
        check_eq!(metrics, 9);
        let mut delivered = None;
        let full = emit_line(&mut |line| delivered = Some(line.len()), format_args!("{:0320}", 1_u8));
        check_eq!(full, Ok(()));
        check_eq!(delivered, Some(320));
        delivered = None;
        let too_long = emit_line(&mut |line| delivered = Some(line.len()), format_args!("{:0321}", 1_u8));
        check_eq!(too_long, Err(fmt::Error));
        check_eq!(delivered, None);
        Ok(())
    }
}
