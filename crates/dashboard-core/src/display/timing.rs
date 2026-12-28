//! Software-observed transfer timing. This does not measure panel scanout.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::display::telemetry::CompletionRate;
//!
//! let mut meter = CompletionRate::new(0, 0);
//! assert_eq!(meter.sample(500_000, 10), Ok(None), "wait one second");
//! let reading = meter.sample(1_000_000, 20);
//! assert_eq!(
//!     reading.map(|rate| rate.map(|value| value.current.to_bits())),
//!     Ok(Some(20.0_f32.to_bits())),
//!     "twenty completions per second"
//! );
//! ```

use core::fmt::{self, Debug, Formatter};

use num_traits::ToPrimitive as _;

use super::framebuffer::FRAME_BYTES;
use super::pipeline::FrameToken;
use crate::diagnostic_values::fresh;
use crate::input_trace::InputTrace;

/// Rejected observation category; unavailable cycle metadata alone is not an error.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::telemetry::{RenderTrace, TelemetryError};
///
/// let mut trace = RenderTrace::instant(8);
/// trace.end_us = 7;
/// assert_eq!(
///     trace.validate(),
///     Err(TelemetryError::Clock),
///     "render ended before starting"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TelemetryError {
    /// Invalid time order or incoherent input evidence, including impossible ID spans.
    Clock,
    /// Invalid frame identity, pixel payload width, replay or blocking metadata.
    Metadata,
    /// A checked counter/sum would overflow or completion count appears reset.
    Counter,
}
/// Immutable render observations in one monotonic microsecond timebase.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::telemetry::RenderTrace;
///
/// let trace = RenderTrace::instant(20);
/// assert_eq!(trace.active_cycles, None, "no measured cycles");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderTrace {
    /// Render start; sample and consumed input must not be later than this time.
    pub start_us: u64,
    /// Render end, no earlier than start.
    pub end_us: u64,
    /// Submission time, no earlier than render end.
    pub queued_us: u64,
    /// Measured wait portion between render end and queue, in microseconds.
    pub blocked_us: u64,
    /// Source sample timestamp; `None` denotes unavailable sample-age evidence.
    pub sample_us: Option<u64>,
    /// Measured active render cycles; `None` is unavailable, not a zero measurement.
    pub active_cycles: Option<u64>,
    /// Qualified consumed input batch represented by this frame, if any.
    pub input: Option<InputTrace>,
}

impl RenderTrace {
    /// Returns a zero-duration render at monotonic `at_us`, with optional sample,
    /// cycle and input observations absent; useful for synthetic/boot frames.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::RenderTrace;
    ///
    /// let trace = RenderTrace::instant(42);
    /// assert_eq!(
    ///     (trace.start_us, trace.end_us, trace.queued_us),
    ///     (42, 42, 42),
    ///     "no elapsed work"
    /// );
    /// ```
    #[inline]
    #[must_use = "a synthetic render is returned without recording a transfer"]
    pub const fn instant(at_us: u64) -> Self {
        Self {
            start_us: at_us,
            end_us: at_us,
            queued_us: at_us,
            blocked_us: 0,
            sample_us: None,
            active_cycles: None,
            input: None,
        }
    }

    /// Requires ordered times, a feasible input event count for its ID span
    /// and a blocked interval fitting the queue delay.
    ///
    /// # Errors
    /// Returns `Clock` for invalid ordering or input evidence, and `Metadata`
    /// for a blocked interval longer than the delay before submission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::RenderTrace;
    ///
    /// let trace = RenderTrace::instant(10);
    /// assert_eq!(trace.validate(), Ok(()), "equal timestamps are valid");
    /// let mut delayed = trace;
    /// delayed.blocked_us = 1;
    /// assert!(
    ///     RenderTrace::validate(&delayed).is_err(),
    ///     "blocking exceeds queue delay"
    /// );
    /// ```
    #[inline]
    pub fn validate(&self) -> Result<(), TelemetryError> {
        if self.start_us > self.end_us
            || self.end_us > self.queued_us
            || self.sample_us.is_some_and(|at| at > self.start_us)
            || self.input.is_some_and(|trace| !trace.valid_before(self.start_us))
        {
            return Err(TelemetryError::Clock);
        }
        if self.blocked_us > self.queued_us.abs_diff(self.end_us) {
            return Err(TelemetryError::Metadata);
        }
        Ok(())
    }
}

/// Validated successful software transfer observation; not physical scanout timing.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
///
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
/// assert_eq!(
///     result.map(|trace| trace.total_us()),
///     Ok(15),
///     "render start through completion"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTrace {
    /// Nonzero render identity associated with this transfer.
    token: FrameToken,
    /// Render start in monotonic microseconds.
    render_start_us: u64,
    /// Render completion in the same clock domain.
    render_end_us: u64,
    /// Submission time, after render completion and before payload start.
    queued_us: u64,
    /// Observed blocking after render, bounded by submission delay.
    blocked_us: u64,
    /// Optional source sample time no later than render start.
    sample_us: Option<u64>,
    // Keep availability independent of every u64 value. Flattening this private
    // storage lets the flag use existing padding in each of the 64 ring entries.
    /// Cycle payload; ignored when `cycles_present` is false, zero remains valid.
    active_cycles: u64,
    /// Availability flag independent of every possible cycle count.
    cycles_present: bool,
    /// Optional input batch with validated identity/timestamps.
    input: Option<InputTrace>,
    /// Software time after first polling the payload future, in microseconds.
    started_us: u64,
    /// Software observation after HAL transfer return, in microseconds.
    completed_us: u64,
    /// Positive even RGB565 payload byte count, at most one complete frame.
    payload_bytes: u32,
}

impl FrameTrace {
    /// Returns the checked completion for nonzero `token` and validated `render`.
    ///
    /// Supply payload-poll time `started_us`, HAL-return time `completed_us` (microseconds),
    /// and even `payload_bytes` in 2..=153600.
    ///
    /// # Errors
    /// Propagates render validation errors. Returns `Clock` for reversed timing
    /// or `Metadata` for invalid size or identity. No hardware is inspected.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|trace| trace.payload_bytes()),
    ///     Ok(2),
    ///     "one complete RGB565 pixel"
    /// );
    /// assert!(
    ///     FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 1).is_err(),
    ///     "reject half a pixel"
    /// );
    /// ```
    #[inline]
    pub fn finish(
        token: FrameToken,
        render: RenderTrace,
        started_us: u64,
        completed_us: u64,
        payload_bytes: u32,
    ) -> Result<Self, TelemetryError> {
        render.validate()?;
        if render.queued_us > started_us || started_us > completed_us {
            return Err(TelemetryError::Clock);
        }
        if token.sequence == 0
            || payload_bytes == 0
            || !usize::try_from(payload_bytes).is_ok_and(|bytes| bytes <= FRAME_BYTES)
            || !payload_bytes.is_multiple_of(2)
        {
            return Err(TelemetryError::Metadata);
        }
        Ok(Self {
            token,
            render_start_us: render.start_us,
            render_end_us: render.end_us,
            queued_us: render.queued_us,
            blocked_us: render.blocked_us,
            sample_us: render.sample_us,
            active_cycles: render.active_cycles.unwrap_or(0),
            cycles_present: render.active_cycles.is_some(),
            input: render.input,
            started_us,
            completed_us,
            payload_bytes,
        })
    }

    /// Returns the completed render's immutable buffer/generation identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::token(&frame)),
    ///     Ok(token),
    ///     "retain the generation"
    /// );
    /// ```
    #[inline]
    #[must_use = "querying a token does not change buffer ownership"]
    pub const fn token(&self) -> FrameToken { self.token }

    /// Returns original render metadata, preserving unavailable cycle observations.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut render = RenderTrace::instant(10);
    /// render.active_cycles = Some(0);
    /// let result = FrameTrace::finish(token, render, 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::render(&frame).active_cycles),
    ///     Ok(Some(0)),
    ///     "retain measured zero"
    /// );
    /// ```
    #[inline]
    #[must_use = "the returned snapshot preserves absent observations"]
    pub fn render(&self) -> RenderTrace {
        RenderTrace {
            start_us: self.render_start_us,
            end_us: self.render_end_us,
            queued_us: self.queued_us,
            blocked_us: self.blocked_us,
            sample_us: self.sample_us,
            active_cycles: self.cycles_present.then_some(self.active_cycles),
            input: self.input,
        }
    }

    /// Returns the software payload-start observation in monotonic microseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::started_us(&frame)),
    ///     Ok(15),
    ///     "first payload poll"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn started_us(&self) -> u64 { self.started_us }

    /// Returns the software HAL-completion observation in monotonic microseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::completed_us(&frame)),
    ///     Ok(25),
    ///     "software completion"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn completed_us(&self) -> u64 { self.completed_us }

    /// Returns RGB565 payload bytes, excluding command/window overhead.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::payload_bytes(&frame)),
    ///     Ok(2),
    ///     "exclude command bytes"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn payload_bytes(&self) -> u32 { self.payload_bytes }

    /// Returns elapsed render microseconds, including any intervening waits/interrupts.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::render_us(&frame)),
    ///     Ok(0),
    ///     "instantaneous render"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn render_us(&self) -> u64 { self.render_end_us.abs_diff(self.render_start_us) }

    /// Returns microseconds from submission to payload-start observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::queue_us(&frame)),
    ///     Ok(5),
    ///     "submission to first poll"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn queue_us(&self) -> u64 { self.started_us.abs_diff(self.queued_us) }

    /// Returns software-observed transfer microseconds; executor latency is included.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::transfer_observed_us(&frame)),
    ///     Ok(10),
    ///     "poll to completion"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn transfer_observed_us(&self) -> u64 { self.completed_us.abs_diff(self.started_us) }

    /// Returns end-to-end microseconds from render start through HAL completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::total_us(&frame)),
    ///     Ok(15),
    ///     "end to end"
    /// );
    /// ```
    #[inline]
    #[must_use = "the observation is returned by value"]
    pub const fn total_us(&self) -> u64 { self.completed_us.abs_diff(self.render_start_us) }

    /// Returns sample age at completion in microseconds, or `None` without a sample.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::sample_age_us(&frame)),
    ///     Ok(None),
    ///     "missing sample"
    /// );
    /// let mut render = RenderTrace::instant(10);
    /// render.sample_us = Some(7);
    /// let observed = FrameTrace::finish(token, render, 15, 25, 2);
    /// assert_eq!(
    ///     observed.map(|frame| FrameTrace::sample_age_us(&frame)),
    ///     Ok(Some(18)),
    ///     "age at completion"
    /// );
    /// ```
    #[inline]
    #[must_use = "a missing sample has no measurable age"]
    pub fn sample_age_us(&self) -> Option<u64> { self.completed_us.checked_sub(self.sample_us?) }

    /// Returns oldest represented input observation age at completion, in
    /// microseconds, or `None` when this frame represents no qualified batch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    /// use dashboard_core::input_trace::InputTrace;
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::input_age_us(&frame)),
    ///     Ok(None),
    ///     "no input batch"
    /// );
    /// let mut render = RenderTrace::instant(10);
    /// render.input = Some(InputTrace {
    ///     first_id: 1,
    ///     last_id: 1,
    ///     observed_us: 4,
    ///     accepted_us: 6,
    ///     consumed_us: 8,
    ///     events: 1,
    /// });
    /// let observed = FrameTrace::finish(token, render, 15, 25, 2);
    /// assert_eq!(
    ///     observed.map(|frame| FrameTrace::input_age_us(&frame)),
    ///     Ok(Some(21)),
    ///     "age at completion"
    /// );
    /// ```
    #[inline]
    #[must_use = "a missing batch has no measurable age"]
    pub fn input_age_us(&self) -> Option<u64> { self.completed_us.checked_sub(self.input?.observed_us) }

    /// Returns microseconds from latest batch consumption to completion, or
    /// `None` when no qualified input batch is represented.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace};
    /// use dashboard_core::input_trace::InputTrace;
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// assert_eq!(
    ///     result.map(|frame| FrameTrace::input_after_consume_us(&frame)),
    ///     Ok(None),
    ///     "no consumption time"
    /// );
    /// let mut render = RenderTrace::instant(10);
    /// render.input = Some(InputTrace {
    ///     first_id: 1,
    ///     last_id: 1,
    ///     observed_us: 4,
    ///     accepted_us: 6,
    ///     consumed_us: 8,
    ///     events: 1,
    /// });
    /// let observed = FrameTrace::finish(token, render, 15, 25, 2);
    /// assert_eq!(
    ///     observed.map(|frame| FrameTrace::input_after_consume_us(&frame)),
    ///     Ok(Some(17)),
    ///     "age at completion"
    /// );
    /// ```
    #[inline]
    #[must_use = "a missing batch has no consumption time"]
    pub fn input_after_consume_us(&self) -> Option<u64> { self.completed_us.checked_sub(self.input?.consumed_us) }
}

/// Oldest entries are overwritten; rejected stale/duplicate records do not count.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
///
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
/// let mut ring = TraceRing::<1>::new();
/// assert!(
///     result.is_ok_and(|frame| ring.push(frame)),
///     "retain first frame"
/// );
/// assert_eq!(ring.len(), 1, "one retained transfer");
/// ```
pub struct TraceRing<const N: usize> {
    /// Fixed storage; initialized entries are always `Some`.
    records: [Option<FrameTrace>; N],
    /// Next write slot modulo nonzero capacity `N`.
    next: usize,
    /// Retained count, at most `N`.
    len: usize,
    /// Saturating lifetime number of overwritten oldest entries.
    overwritten: u64,
}

impl<const N: usize> Default for TraceRing<N> {
    /// Returns an empty ring, as exercised by
    /// [`one_slot_preserves_newest_and_saturates_losses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/timing.rs).
    ///
    /// # Panics
    /// Zero capacity has no usable slot.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl<const N: usize> TraceRing<N> {
    /// Returns an empty fixed-capacity ring.
    ///
    /// # Panics
    /// A zero capacity cannot retain a completed trace and is rejected.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::TraceRing;
    ///
    /// let ring = TraceRing::<64>::new();
    /// assert!(ring.is_empty(), "no retained frames");
    /// ```
    #[inline]
    #[must_use = "the returned value owns the observation state"]
    pub const fn new() -> Self {
        assert!(N > 0, "trace capacity must be nonzero");
        Self {
            records: [None; N],
            next: 0,
            len: 0,
            overwritten: 0,
        }
    }

    /// Returns initialized entry count, at most `N`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// assert_eq!(ring.len(), 1, "exactly one observation");
    /// ```
    #[inline]
    #[must_use = "reading the ring length does not consume a trace"]
    pub const fn len(&self) -> usize { self.len }

    /// Returns true before the first accepted trace.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// assert!(!ring.is_empty(), "first accepted transfer");
    /// ```
    #[inline]
    #[must_use = "this query only checks whether a trace has been retained"]
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    /// Returns the saturating count of accepted traces replacing old entries.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// let next = FrameToken {
    ///     buffer: BufferId::Second,
    ///     sequence: 2,
    /// };
    /// let newer = FrameTrace::finish(next, RenderTrace::instant(25), 25, 30, 2);
    /// assert!(
    ///     newer.is_ok_and(|frame| ring.push(frame)),
    ///     "replace the oldest"
    /// );
    /// assert_eq!(ring.overwritten(), 1, "one overwrite");
    /// ```
    #[inline]
    #[must_use = "reading the overwrite count does not reset it"]
    pub const fn overwritten(&self) -> u64 { self.overwritten }

    /// Returns a copy of the newest trace, or `None` for an empty ring.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert_eq!(ring.latest(), None, "empty ring");
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// assert_eq!(
    ///     ring.latest().map(|frame| frame.token()),
    ///     Some(token),
    ///     "latest generation"
    /// );
    /// ```
    #[inline]
    #[must_use = "reading the most recent observation does not consume it"]
    pub fn latest(&self) -> Option<FrameTrace> { self.get(self.len.checked_sub(1)?) }

    /// Returns a copy at `oldest_index` relative to the oldest retained entry,
    /// or `None` outside the retained count.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// assert_eq!(
    ///     ring.get(0).map(|frame| frame.token()),
    ///     Some(token),
    ///     "oldest generation"
    /// );
    /// assert_eq!(ring.get(1), None, "past the end");
    /// ```
    #[inline]
    #[must_use = "reading a retained trace does not remove it"]
    pub fn get(
        &self,
        oldest_index: usize,
    ) -> Option<FrameTrace> {
        if oldest_index >= self.len {
            return None;
        }
        // Before the first wrap, the oldest slot is zero. Once full,
        // the next write points at the oldest retained generation.
        let slot = if self.len == N {
            self.next.checked_add(oldest_index)?.checked_rem(N)?
        } else {
            oldest_index
        };
        self.records.get(slot).copied().flatten()
    }

    /// Appends `trace` and returns true, overwriting the oldest when full.
    /// Returns false without mutation for a nonincreasing generation or reversed
    /// completion time; equal completion timestamps are allowed for newer IDs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TraceRing};
    ///
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let result = FrameTrace::finish(token, RenderTrace::instant(10), 15, 25, 2);
    /// let mut ring = TraceRing::<1>::new();
    /// assert!(
    ///     result.is_ok_and(|frame| ring.push(frame)),
    ///     "retain first frame"
    /// );
    /// assert!(
    ///     result.is_ok_and(|frame| !ring.push(frame)),
    ///     "reject repeated generation"
    /// );
    /// ```
    #[inline]
    pub fn push(
        &mut self,
        trace: FrameTrace,
    ) -> bool {
        if self
            .latest()
            .is_some_and(|last| trace.token.sequence <= last.token.sequence || trace.completed_us < last.completed_us)
        {
            return false;
        }
        let Some(slot) = self.records.get_mut(self.next) else {
            return false;
        };
        *slot = Some(trace);
        self.next = if self.next == N.saturating_sub(1) {
            0
        } else {
            self.next.saturating_add(1)
        };
        if self.len == N {
            self.overwritten = self.overwritten.saturating_add(1);
        } else {
            self.len = self.len.saturating_add(1);
        }
        true
    }
}

/// Completed HAL transfers per second; neither value measures physical scanout.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::telemetry::{CompletionRate, FrameRate};
///
/// let mut meter = CompletionRate::new(0, 0);
/// let result = meter.sample(1_000_000, 2);
/// assert_eq!(
///     result,
///     Ok(Some(FrameRate {
///         current: 2.0,
///         average: 2.0
///     })),
///     "first complete window"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRate {
    /// Count delta divided by the latest observation window (at least one second).
    pub current: f32,
    /// Lifetime count delta divided by elapsed time since estimator construction.
    pub average: f32,
}

/// Rate from completed HAL writes, with elapsed-time weighting across windows.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::telemetry::CompletionRate;
///
/// let mut meter = CompletionRate::new(0, 0);
/// assert_eq!(meter.sample(999_999, 2), Ok(None), "no early report");
/// ```
#[derive(Debug)]
pub struct CompletionRate {
    /// Construction timestamp in monotonic microseconds.
    origin_us: u64,
    /// Most recent accepted sample timestamp.
    last_us: u64,
    /// Most recent accepted wrapping `u32` completion counter.
    last_count: u32,
    /// Start of the current reporting interval in microseconds.
    window_us: u64,
    /// Cumulative accepted count at the current interval's start.
    window_count: u64,
    /// Checked cumulative count delta since construction.
    total_count: u64,
    /// Timestamp/rate of latest complete interval; cleared by rejected observations.
    latest: Option<(u64, FrameRate)>,
}

impl CompletionRate {
    /// Returns an estimator based at `now_us` (monotonic microseconds) and the
    /// current wrapping lifetime `completed` count; prior completions are excluded.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::CompletionRate;
    ///
    /// let mut meter = CompletionRate::new(0, 100);
    /// let rate = meter.sample(1_000_000, 105);
    /// assert_eq!(
    ///     rate.map(|item| item.map(|value| value.current.to_bits())),
    ///     Ok(Some(5.0_f32.to_bits())),
    ///     "exclude initial count"
    /// );
    /// ```
    #[inline]
    #[must_use = "the returned value owns the observation state"]
    pub const fn new(
        now_us: u64,
        completed: u32,
    ) -> Self {
        Self {
            origin_us: now_us,
            last_us: now_us,
            last_count: completed,
            window_us: now_us,
            window_count: 0,
            total_count: 0,
            latest: None,
        }
    }

    /// A missing first window, rejected observation or expired rate is unknown.
    /// Returns the cached rate at `now_us` only within the shared two-second
    /// freshness bound and without reversal relative to its timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::CompletionRate;
    ///
    /// let mut meter = CompletionRate::new(0, 0);
    /// assert_eq!(meter.latest(0), None, "no complete interval");
    /// assert!(meter.sample(1_000_000, 0).is_ok(), "idle interval");
    /// assert!(meter.latest(3_000_000).is_some(), "inclusive freshness");
    /// assert_eq!(meter.latest(3_000_001), None, "expired observation");
    /// ```
    #[inline]
    #[must_use = "reading the most recent observation does not consume it"]
    pub fn latest(
        &self,
        now_us: u64,
    ) -> Option<FrameRate> {
        let (at, rate) = self.latest?;
        fresh(at, now_us).then_some(rate)
    }

    /// Samples wrapping `completed` count at monotonic `now_us` in microseconds.
    ///
    /// Returns `Some(rate)` after at least one second or `None` while accumulating.
    /// Wrapping deltas below `2^31` are accepted. Counts and durations round once
    /// to binary32 before scaling to completions per second.
    ///
    /// # Errors
    /// Reversed time returns `Clock`. A delta of at least `2^31`, cumulative overflow
    /// or an unrepresentable rate operand returns `Counter`. Errors clear the cached
    /// rate while retaining the last accepted baselines for a retry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::telemetry::CompletionRate;
    ///
    /// let mut meter = CompletionRate::new(0, 0);
    /// assert_eq!(
    ///     meter.sample(500_000, 4),
    ///     Ok(None),
    ///     "accumulate for a full second"
    /// );
    /// assert!(meter.sample(499_999, 4).is_err(), "reject clock reversal");
    /// ```
    #[inline]
    pub fn sample(
        &mut self,
        now_us: u64,
        completed: u32,
    ) -> Result<Option<FrameRate>, TelemetryError> {
        if now_us < self.last_us {
            self.latest = None;
            return Err(TelemetryError::Clock);
        }
        let delta = completed.wrapping_sub(self.last_count);
        // A backwards reset must not masquerade as billions of completed frames.
        if delta >= 1_u32 << 31_u32 {
            self.latest = None;
            return Err(TelemetryError::Counter);
        }
        let Some(total_count) = self.total_count.checked_add(u64::from(delta)) else {
            self.latest = None;
            return Err(TelemetryError::Counter);
        };
        let window_elapsed = now_us.abs_diff(self.window_us);
        let reading = if window_elapsed >= 1_000_000 {
            // Both intervals are positive. Round each operand directly to binary32
            // once, including counts beyond its exact 24-bit integer range.
            let interval_rate = per_second(total_count.abs_diff(self.window_count), window_elapsed);
            let lifetime_rate = per_second(total_count, now_us.abs_diff(self.origin_us));
            let (Some(current), Some(average)) = (interval_rate, lifetime_rate) else {
                self.latest = None;
                return Err(TelemetryError::Counter);
            };
            Some(FrameRate { current, average })
        } else {
            None
        };
        self.total_count = total_count;
        self.last_us = now_us;
        self.last_count = completed;
        let Some(rate) = reading else {
            return Ok(None);
        };
        self.window_us = now_us;
        self.window_count = total_count;
        self.latest = Some((now_us, rate));
        Ok(Some(rate))
    }
}

/// Returns the software rate for `frames` in positive `elapsed_us` microseconds, or
/// `None` for a zero interval or unavailable conversion.
///
/// Two over one second yields 2.0 in [`binary32_rates_preserve_rounding_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/timing.rs).
fn per_second(
    frames: u64,
    elapsed_us: u64,
) -> Option<f32> {
    if elapsed_us == 0 {
        return None;
    }
    Some(frames.to_f32()? * 1_000_000.0 / elapsed_us.to_f32()?)
}

impl<const N: usize> Debug for TraceRing<N> {
    /// Report occupancy and losses without walking the trace records.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A one-slot ring reports saturated overwrite counts in
    /// [`one_slot_preserves_newest_and_saturates_losses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/timing.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("TraceRing")
            .field("len", &self.len)
            .field("overwritten", &self.overwritten)
            .finish_non_exhaustive()
    }
}

/// A completed frame is counted once in a single measurement timeline.
impl !Copy for CompletionRate {}

#[cfg(test)]
mod tests {
    //! Extreme observations and nonwrapping evidence around private state boundaries.
    use super::{
        CompletionRate,
        FrameRate,
        FrameToken,
        FrameTrace,
        RenderTrace,
        TelemetryError,
        TraceRing,
        per_second,
    };
    use crate::display::pipeline::BufferId;

    /// The first odd integer above `2^24` rounds down to the even significand.
    ///
    /// # Panics
    /// Fails on truncation or changed conversion order at the first and last boundaries.
    #[test]
    fn binary32_rates_preserve_rounding_order() {
        assert_eq!(per_second(1, 0), None);
        for (count, micros, expected) in [
            (2, 1_000_000, 2.0_f32),
            (0x0100_0001, 0x0100_0000, 1_000_000.0),
            // Going via binary64 would round down to the midpoint and lose two ULPs.
            (
                0x0040_0000_4000_0001,
                0x0040_0000_0000_0000,
                f32::from_bits(0x4974_2402),
            ),
            (u64::MAX, u64::MAX, 1_000_000.0),
        ] {
            assert_eq!(per_second(count, micros).map(f32::to_bits), Some(expected.to_bits()));
        }
    }

    /// A one-slot ring retains the last valid generation, including a real cycle count of zero.
    ///
    /// # Panics
    /// Fails for a lost sample, wrapped counter or acceptance of a duplicate generation.
    #[test]
    fn one_slot_preserves_newest_and_saturates_losses() {
        let mut ring = TraceRing::<1>::default();
        assert_eq!(ring.latest(), None);
        ring.overwritten = u64::MAX;
        for (sequence, cycles) in [(1, None), (2, Some(0)), (3, Some(u64::MAX))] {
            let mut render = RenderTrace::instant(u64::MAX);
            render.active_cycles = cycles;
            render.sample_us = Some(0);
            let token = FrameToken {
                buffer: BufferId::First,
                sequence,
            };
            let trace = FrameTrace::finish(token, render, u64::MAX, u64::MAX, 153_600);
            assert!(trace.is_ok_and(|value| ring.push(value)), "valid transfer");
            assert!(trace.is_ok_and(|value| !ring.push(value)), "duplicate must fail");
            assert_eq!(ring.get(0).map(|value| value.render()), Some(render));
            assert_eq!(ring.get(usize::MAX), None);
            assert_eq!(ring.latest().and_then(|value| value.sample_age_us()), Some(u64::MAX));
            assert_eq!(ring.overwritten(), u64::MAX);
        }
        assert!(
            heapless::format!(96; "{ring:?}").is_ok_and(|line| line.contains("overwritten: 18446744073709551615")),
            "losses remain visible"
        );
    }

    /// The half-range boundary is rejected, and an overflowing lifetime delta leaves retry state intact.
    ///
    /// # Panics
    /// Fails if a rejected sample overwrites the baseline, keeps a cached rate or becomes zero.
    #[test]
    fn rejected_samples_expire_the_rate_without_committing_the_baseline() {
        let mut meter = CompletionRate::new(0, u32::MAX);
        assert_eq!(
            meter.sample(1_000_000, 0),
            Ok(Some(FrameRate {
                current: 1.0,
                average: 1.0
            }))
        );
        assert!(meter.latest(3_000_000).is_some(), "inclusive freshness");
        assert_eq!(meter.latest(3_000_001), None);
        assert_eq!(meter.sample(2_000_000, 0x8000_0000), Err(TelemetryError::Counter));
        assert_eq!(meter.latest(2_000_000), None);
        assert_eq!(
            meter.sample(2_000_000, 1),
            Ok(Some(FrameRate {
                current: 1.0,
                average: 1.0
            }))
        );
        meter.total_count = u64::MAX;
        let before = (
            meter.last_us,
            meter.last_count,
            meter.total_count,
            meter.window_count,
            meter.window_us,
        );
        assert_eq!(meter.sample(3_000_000, 2), Err(TelemetryError::Counter));
        assert_eq!(meter.latest(3_000_000), None);
        assert_eq!(
            (
                meter.last_us,
                meter.last_count,
                meter.total_count,
                meter.window_count,
                meter.window_us
            ),
            before
        );
    }
}
