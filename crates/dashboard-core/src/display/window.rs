//! Completed-transfer distributions over nonoverlapping windows of at least
//! thirty seconds. One owner, no allocation, no hardware or lock operations.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::display::window::{FrameWindow, WINDOW_US};
//! use dashboard_core::input_trace::InputCounters;
//!
//! let mut samples = FrameWindow::new(0);
//! let idle = samples.report(WINDOW_US, InputCounters::ZERO);
//! assert_eq!(
//!     idle.map(|report| report.map(|value| value.frames)),
//!     Ok(Some(0)),
//!     "idle report"
//! );
//! ```
/// Minimum elapsed microseconds before a report closes the current window.
pub const WINDOW_US: u64 = 30_000_000;
/// Number of timing distributions in the versioned export order.
pub const METRICS: usize = 9;
pub use self::accumulation::*;

mod accumulation {
    //! Keep each frame admission and the report that consumes it under one owner.
    use core::fmt::{self, Debug, Formatter};

    use super::{METRICS, WINDOW_US};
    use crate::display::timing::{FrameTrace, TelemetryError};
    use crate::input_trace::InputCounters;
    use crate::metrics::{Distribution, Histogram};

    // Metric indices are the versioned RTT format: interval, render, queue,
    // transfer, blocked, sample age, oldest input age, latest consume age, overlap.
    /// Snapshot of a closed observation window, including idle windows with no frames.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::window::{FrameWindow, WINDOW_US, WindowReport};
    /// use dashboard_core::input_trace::InputCounters;
    ///
    /// let mut window = FrameWindow::new(0);
    /// let report = window.report(WINDOW_US, InputCounters::ZERO);
    /// let counts =
    ///     report.map(|item| item.map(|value: WindowReport| (value.sequence, value.payload_bytes)));
    /// assert_eq!(
    ///     counts,
    ///     Ok(Some((1, 0))),
    ///     "idle reports still advance the sequence"
    /// );
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct WindowReport {
        /// Nonzero monotonically increasing report ID; never wraps.
        pub sequence: u64,
        /// Inclusive observation-window start in monotonic microseconds.
        pub start_us: u64,
        /// Report timestamp in microseconds; also the next window's start.
        pub end_us: u64,
        /// Accepted completed traces in this window, not render attempts.
        pub frames: u32,
        /// Sum of accepted RGB565 payload bytes, excluding bus commands.
        pub payload_bytes: u64,
        /// Sum of observed active render cycles, or `None` if any are absent/overflow.
        pub active_cycles: Option<u64>,
        /// Saturating count of rejected frame/report operations in this window.
        pub rejected: u64,
        /// Microsecond distributions: completion interval, render, queue, transfer,
        /// blocked, sample age, oldest input age, latest consume age, render/transfer overlap.
        pub metrics: [Distribution; METRICS],
        /// Lifetime counters, not per-window deltas. The collector detects reset.
        pub inputs: InputCounters,
    }

    /// Nine distinct microsecond distributions in the fixed RTT export order.
    ///
    /// Each lane initializes in the board's static owner without a temporary
    /// array of histograms. Keep the same size and alignment as the wire-order bank.
    #[repr(C)]
    struct Histograms {
        /// Time between consecutive completed transfers.
        interval: Histogram<976>,
        /// Render wall time, including suspension.
        render: Histogram<976>,
        /// Delay from submission until payload polling.
        queue: Histogram<976>,
        /// Observed transfer duration.
        transfer: Histogram<976>,
        /// Submission delay caused by blocking.
        blocked: Histogram<976>,
        /// Source sample age at completion.
        sample: Histogram<976>,
        /// Oldest represented input age at completion.
        input: Histogram<976>,
        /// Latest input consumption age at completion.
        consume: Histogram<976>,
        /// Overlap with the previous transfer.
        overlap: Histogram<976>,
    }

    impl Histograms {
        /// Return exclusive lanes in `WindowReport::metrics` order for one pass.
        ///
        /// A single frame contributes one render sample, even without an interval, in
        /// [`count_sum_and_export_identity_exhaustion_do_not_partially_mutate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/window.rs).
        #[inline]
        const fn lanes(&mut self) -> [&mut Histogram<976>; METRICS] {
            [
                &mut self.interval,
                &mut self.render,
                &mut self.queue,
                &mut self.transfer,
                &mut self.blocked,
                &mut self.sample,
                &mut self.input,
                &mut self.consume,
                &mut self.overlap,
            ]
        }
    }

    /// Single-owner accumulator with fixed histogram storage and checked counts.
    ///
    /// Firmware constructs this large value directly in its static owner. A local
    /// instance requires space for nine histograms and should only be used on hosts
    /// with enough stack.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::window::{FrameWindow, WINDOW_US};
    /// use dashboard_core::input_trace::InputCounters;
    ///
    /// let mut window = FrameWindow::new(0);
    /// assert_eq!(
    ///     window.report(1, InputCounters::ZERO),
    ///     Ok(None),
    ///     "keep the window open"
    /// );
    /// let result = window.report(WINDOW_US, InputCounters::ZERO);
    /// assert_eq!(
    ///     result.map(|item| item?.active_cycles),
    ///     Ok(Some(0)),
    ///     "idle cycles"
    /// );
    /// ```
    pub struct FrameWindow {
        /// Current window's start in monotonic microseconds.
        start_us: u64,
        /// Most recent accepted completion or report-call timestamp.
        last_us: u64,
        /// Last exported report ID, zero before first export.
        sequence: u64,
        /// Last accepted trace, retained across windows to preserve idle intervals.
        previous: Option<FrameTrace>,
        /// Last represented input batch ID, retained across windows to reject replay.
        last_input: u64,
        /// Accepted traces since the last successful report.
        frames: u32,
        /// Checked RGB565 payload byte sum for the current window.
        payload_bytes: u64,
        /// Checked cycle sum; once unavailable it stays absent until window reset.
        active_cycles: Option<u64>,
        /// Saturating current-window rejected-operation count.
        rejected: u64,
        /// Fixed logarithmic timing histograms in [`WindowReport::metrics`] order.
        metrics: Histograms,
    }

    impl FrameWindow {
        /// Returns an empty accumulator starting at monotonic `start_us` microseconds.
        /// No prior transfer/input identity or physical timing is inferred.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_core::display::telemetry::TelemetryError;
        /// use dashboard_core::display::window::FrameWindow;
        /// use dashboard_core::input_trace::InputCounters;
        ///
        /// let mut window = FrameWindow::new(42);
        /// assert_eq!(
        ///     window.report(41, InputCounters::ZERO),
        ///     Err(TelemetryError::Clock),
        ///     "before origin"
        /// );
        /// ```
        #[inline]
        #[must_use = "the returned owner holds all frame observations"]
        pub const fn new(start_us: u64) -> Self {
            Self {
                start_us,
                last_us: start_us,
                sequence: 0,
                previous: None,
                last_input: 0,
                frames: 0,
                payload_bytes: 0,
                active_cycles: Some(0),
                rejected: 0,
                metrics: Histograms {
                    interval: Histogram::new(),
                    render: Histogram::new(),
                    queue: Histogram::new(),
                    transfer: Histogram::new(),
                    blocked: Histogram::new(),
                    sample: Histogram::new(),
                    input: Histogram::new(),
                    consume: Histogram::new(),
                    overlap: Histogram::new(),
                },
            }
        }

        /// Adds validated `trace` if time, generation and input identity advance.
        /// Returns success after updating all distributions and totals.
        ///
        /// # Errors
        /// Invalid clocks, reused identities and exhausted counters increment only
        /// the saturating rejection count.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
        /// use dashboard_core::display::telemetry::{FrameTrace, RenderTrace, TelemetryError};
        /// use dashboard_core::display::window::FrameWindow;
        ///
        /// let token = FrameToken {
        ///     buffer: BufferId::First,
        ///     sequence: 1,
        /// };
        /// let trace = FrameTrace::finish(token, RenderTrace::instant(0), 0, 0, 2);
        /// let mut window = FrameWindow::new(0);
        /// assert_eq!(
        ///     trace.and_then(|frame| window.record(frame)),
        ///     Ok(()),
        ///     "one pixel"
        /// );
        /// assert_eq!(
        ///     trace.and_then(|frame| window.record(frame)),
        ///     Err(TelemetryError::Metadata),
        ///     "duplicate identity"
        /// );
        /// ```
        #[inline]
        pub fn record(
            &mut self,
            trace: FrameTrace,
        ) -> Result<(), TelemetryError> {
            match self.preflight(trace) {
                Ok((frames, bytes)) => {
                    self.commit(trace, frames, bytes);
                    Ok(())
                }
                Err(error) => {
                    self.rejected = self.rejected.saturating_add(1);
                    Err(error)
                }
            }
        }

        /// Return the next frame and payload byte counts after validating `trace`.
        ///
        /// The count at `u32::MAX` rejects the next frame before changing a bin in
        /// [`count_sum_and_export_identity_exhaustion_do_not_partially_mutate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/window.rs).
        ///
        /// # Errors
        /// Reversed timing, repeated identities or overflowing counters reject the whole record.
        fn preflight(
            &self,
            trace: FrameTrace,
        ) -> Result<(u32, u64), TelemetryError> {
            if trace.completed_us() < self.last_us
                || self.previous.is_some_and(|old| trace.started_us() < old.completed_us())
            {
                return Err(TelemetryError::Clock);
            }
            if self
                .previous
                .is_some_and(|old| trace.token().sequence <= old.token().sequence)
                || trace
                    .render()
                    .input
                    .is_some_and(|input| input.first_id <= self.last_input)
            {
                return Err(TelemetryError::Metadata);
            }
            // Preflight every fallible addition before changing any bin. Each
            // histogram receives at most one sample per accepted frame.
            let frames = self.frames.checked_add(1).ok_or(TelemetryError::Counter)?;
            let bytes = self
                .payload_bytes
                .checked_add(u64::from(trace.payload_bytes()))
                .ok_or(TelemetryError::Counter)?;
            Ok((frames, bytes))
        }

        /// Commit preflighted `trace` with its next totals `frames` and `bytes`.
        ///
        /// An overflowing cycle sum leaves the frame and timing valid in
        /// [`count_sum_and_export_identity_exhaustion_do_not_partially_mutate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/window.rs).
        ///
        /// # Panics
        /// A rejected bin would violate the internal invariant that every histogram
        /// receives at most one sample per accepted frame since the last reset.
        fn commit(
            &mut self,
            trace: FrameTrace,
            frames: u32,
            bytes: u64,
        ) {
            // Missing/overflowing cycle observations do not discard valid transfer
            // counts or timing. The sum remains unavailable for this entire window.
            let cycles = self
                .active_cycles
                .zip(trace.render().active_cycles)
                .and_then(|(total, next)| total.checked_add(next));
            let values = [
                self.previous
                    .map(|old| trace.completed_us().abs_diff(old.completed_us())),
                Some(trace.render_us()),
                Some(trace.queue_us()),
                Some(trace.transfer_observed_us()),
                Some(trace.render().blocked_us),
                trace.sample_age_us(),
                trace.input_age_us(),
                trace.input_after_consume_us(),
                self.previous.map(|old| {
                    trace
                        .render()
                        .end_us
                        .min(old.completed_us())
                        .saturating_sub(trace.render().start_us.max(old.started_us()))
                }),
            ];
            for (histogram, observation) in self.metrics.lanes().into_iter().zip(values) {
                if let Some(value) = observation {
                    assert!(
                        histogram.record(value),
                        "preflight guarantees one available sample per metric"
                    );
                }
            }
            self.frames = frames;
            self.payload_bytes = bytes;
            self.active_cycles = cycles;
            self.last_us = trace.completed_us();
            self.previous = Some(trace);
            if let Some(input) = trace.render().input {
                self.last_input = input.last_id;
            }
        }

        /// Closes a window at monotonic `now_us` with supplied lifetime `inputs`
        /// counters.
        ///
        /// Returns `None` before 30 seconds, otherwise a report and resets
        /// window totals while retaining prior frame/input identities.
        ///
        /// # Errors
        /// Reversed time or report-ID overflow increments rejections.
        /// An ordered call advances the clock even if no report is emitted.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_core::display::telemetry::TelemetryError;
        /// use dashboard_core::display::window::{FrameWindow, WINDOW_US};
        /// use dashboard_core::input_trace::InputCounters;
        ///
        /// let mut window = FrameWindow::new(0);
        /// let closed = window.report(WINDOW_US, InputCounters::ZERO);
        /// assert_eq!(
        ///     closed.map(|item| item.map(|value| value.end_us)),
        ///     Ok(Some(WINDOW_US)),
        ///     "inclusive deadline"
        /// );
        /// assert_eq!(
        ///     window.report(0, InputCounters::ZERO),
        ///     Err(TelemetryError::Clock),
        ///     "reversed time"
        /// );
        /// ```
        #[inline]
        pub fn report(
            &mut self,
            now_us: u64,
            inputs: InputCounters,
        ) -> Result<Option<WindowReport>, TelemetryError> {
            if now_us < self.last_us {
                self.rejected = self.rejected.saturating_add(1);
                return Err(TelemetryError::Clock);
            }
            self.last_us = now_us;
            if now_us.abs_diff(self.start_us) < WINDOW_US {
                return Ok(None);
            }
            let Some(sequence) = self.sequence.checked_add(1) else {
                self.rejected = self.rejected.saturating_add(1);
                return Err(TelemetryError::Counter);
            };
            let report = WindowReport {
                sequence,
                start_us: self.start_us,
                end_us: now_us,
                frames: self.frames,
                payload_bytes: self.payload_bytes,
                active_cycles: self.active_cycles,
                rejected: self.rejected,
                metrics: self.metrics.lanes().map(|histogram| histogram.summary()),
                inputs,
            };
            // Keep previous frame/input identity across windows, including idle
            // windows. A resumed interval includes the entire observed idle gap.
            for histogram in self.metrics.lanes() {
                histogram.clear();
            }
            self.sequence = sequence;
            self.start_us = now_us;
            self.frames = 0;
            self.payload_bytes = 0;
            self.active_cycles = Some(0);
            self.rejected = 0;
            Ok(Some(report))
        }
    }

    impl Debug for FrameWindow {
        /// Show completed frame counters and timing without traversing all metrics.
        ///
        /// # Errors
        ///
        /// Returns any error writing this summary to `f`.
        ///
        /// The two rejected records remain visible when the sequence reaches its limit in
        /// [`count_sum_and_export_identity_exhaustion_do_not_partially_mutate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/window.rs).
        #[inline]
        fn fmt(
            &self,
            f: &mut Formatter<'_>,
        ) -> fmt::Result {
            f.debug_struct("FrameWindow")
                .field("sequence", &self.sequence)
                .field("frames", &self.frames)
                .field("last_us", &self.last_us)
                .field("rejected", &self.rejected)
                .finish_non_exhaustive()
        }
    }

    #[cfg(test)]
    /// Counter exhaustion regressions for atomic admission and cycle availability.
    mod tests {
        use super::*;
        use crate::display::pipeline::{BufferId, FrameToken};
        use crate::display::timing::RenderTrace;
        /// Returns unit after checking count/byte overflow leaves bins unchanged,
        /// cycle overflow preserves timing, and report IDs never wrap.
        ///
        /// # Panics
        /// Fails if an invalid counter is admitted or a valid timing sample is lost.
        #[test]
        fn count_sum_and_export_identity_exhaustion_do_not_partially_mutate() {
            assert_eq!(
                size_of::<Histograms>(),
                size_of::<[Histogram<976>; METRICS]>(),
                "bank storage is unchanged"
            );
            assert_eq!(
                align_of::<Histograms>(),
                align_of::<[Histogram<976>; METRICS]>(),
                "bank alignment is unchanged"
            );
            let observation = FrameTrace::finish(
                FrameToken {
                    buffer: BufferId::First,
                    sequence: 1,
                },
                RenderTrace {
                    active_cycles: Some(1),
                    ..RenderTrace::instant(0)
                },
                0,
                0,
                2,
            );

            let mut window = FrameWindow::new(0);
            for (frames, bytes) in [(u32::MAX, 0), (0, u64::MAX)] {
                window.frames = frames;
                window.payload_bytes = bytes;
                assert_eq!(
                    observation.and_then(|sample| window.record(sample)),
                    Err(TelemetryError::Counter)
                );
                assert!(
                    window
                        .metrics
                        .lanes()
                        .iter()
                        .all(|metric| metric.summary().samples == 0),
                    "no metric changes on rejection"
                );
                window.frames = 0;
                window.payload_bytes = 0;
                window.active_cycles = Some(0);
            }
            window.active_cycles = Some(u64::MAX);
            assert_eq!(
                observation.and_then(|sample| window.record(sample)),
                Ok(()),
                "cycle overflow does not reject the frame"
            );
            assert_eq!(window.active_cycles, None);
            assert_eq!(window.frames, 1);
            assert_eq!(window.metrics.render.summary().samples, 1);
            window.sequence = u64::MAX;
            let summary = heapless::format!(128; "{window:?}");
            assert!(
                summary.is_ok_and(|text| text.contains("rejected: 2")),
                "retain the two rejected observations"
            );
            assert_eq!(
                window.report(WINDOW_US, InputCounters::ZERO),
                Err(TelemetryError::Counter)
            );
            assert_eq!(window.sequence, u64::MAX);
        }
    }
}
