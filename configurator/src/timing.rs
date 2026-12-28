//! Monotonic playback and bounded browser CPU/presentation-opportunity timing.
//!
//! Browser timestamps use [High Resolution Time](https://www.w3.org/TR/hr-time-3/);
//! a later animation callback measures presentation opportunity, never panel scanout.
#![cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
use core::cmp::Ordering as TimeOrder;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use num_traits::ToPrimitive as _;
use serde::Serialize;

use crate::events::DiagnosticCount;

/// Process-local owner issuer; checked allocation never wraps to an older owner.
static NEXT_TRACE_OWNER: AtomicUsize = AtomicUsize::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
/// Permanently exhausted capability counter; existing valid permits may still finish.
#[cfg_attr(doc, doc = include_str!("timing/examples/exhaustion.md"))]
pub enum TraceExhaustion {
    /// No distinct capture owner can be issued.
    OwnerIdentity,
    /// This capture cannot issue another distinct recording run.
    RunIdentity,
    /// The current run cannot count another outstanding permit.
    InFlight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
/// Admission state of the capture; stopping retains samples and outstanding permits.
#[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
pub enum TraceStatus {
    /// No open recording interval; valid late evidence can still fall inside the run.
    Stopped,
    /// The current run accepts timestamps from its start onward.
    Recording,
    /// No further admission or restart; stores the checked counter that exhausted.
    Exhausted(
        /// Counter whose exhaustion permanently closed admission.
        TraceExhaustion,
    ),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Trace admission or completion rejection, independent of rendering success.
#[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
pub enum TraceError {
    /// A capability counter exhausted without wrapping.
    Exhausted(
        /// Counter that could not admit a new owner/run/permit.
        TraceExhaustion,
    ),
    /// Timestamp is outside the run, nonfinite, or no run has started.
    OutsideRun,
    /// Clock/duration is invalid or the sample's temporal ordering is inconsistent.
    InvalidTime,
    /// Permit belongs to another owner/run, was consumed, or has no outstanding slot.
    StalePermit,
}

/// Private owner/run capability. Finish or abandon exactly once; never clone it.
#[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
#[derive(Debug)]
pub struct TracePermit {
    /// Capture owner admitted by the checked issuer.
    owner: usize,
    /// Recording run that issued this permit.
    run: u64,
    /// Exact finite input timestamp in milliseconds that completion must echo.
    input_ms: f64,
    /// Finish and abandon share this one-shot claim. The permit stays noncopyable
    /// and preserves thread-safe ownership even after a failed or repeated finish.
    consumed: OnceLock<()>,
}

#[derive(Clone, Debug, Serialize, Copy)]
/// One browser render observation; timestamps share the browser performance origin.
#[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
pub struct TraceSample {
    /// Input observation in milliseconds, matching the issuing permit exactly.
    pub input_ms: f64,
    /// Canvas submission timestamp in milliseconds, at or after input.
    pub canvas_ms: f64,
    /// Later animation opportunity timestamp in milliseconds, at or after submission.
    pub presentation_boundary_ms: f64,
    /// Finite nonnegative CPU/render elapsed milliseconds, not device frame time.
    pub render_ms: f64,
    /// Number of configured widgets for this observation.
    pub widgets: usize,
    /// Number of configured views for this observation.
    pub views: usize,
    /// Whether synthetic warning preview was enabled.
    pub warning_preview: bool,
}

/// Bounded browser CPU/opportunity evidence. Serialization borrows data and
/// cannot duplicate the live owner; there is deliberately no Clone/Deserialize.
#[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
#[derive(Serialize, Debug)]
pub struct TraceCapture {
    /// Distinct process-local owner, absent after issuer exhaustion; never serialized.
    #[serde(skip)]
    owner: Option<usize>,
    /// Checked run identifier; zero means no run has started.
    #[serde(rename = "id")]
    run: u64,
    /// Current evidence admission state.
    status: TraceStatus,
    /// Current run's inclusive start in monotonic browser milliseconds.
    start_ms: f64,
    /// Inclusive terminal boundary when stopped/exhausted, in browser milliseconds.
    end_ms: f64,
    /// Largest accepted start/stop/input timestamp; run boundaries cannot move backward.
    high_water_ms: f64,
    /// Number of issued, unconsumed permits in the current run.
    in_flight: u32,
    /// At most 512 accepted render observations in insertion order.
    samples: Vec<TraceSample>,
    /// At most 512 `(start_ms, duration_ms)` long-task observations.
    long_tasks: Vec<(f64, f64)>,
    /// Saturating count of otherwise valid observations omitted at either capacity.
    dropped: DiagnosticCount,
}

impl Default for TraceCapture {
    /// Returns a stopped empty capture, or exhausted capture if the global issuer is full.
    ///
    /// A fresh recording starts stopped and accepts an ordered start and stop. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self { Self::with_issuer(&NEXT_TRACE_OWNER) }
}

impl TraceCapture {
    /// Claim one checked ID from `issuer`; returns a stopped capture or permanent
    /// owner-exhausted state without incrementing a saturated issuer.
    ///
    /// A saturated issuer cannot alias the previous live capture. See
    /// [`timing_private_owner_issuer_exhaustion_never_wraps_or_mints_aliases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/timing.rs).
    fn with_issuer(issuer: &AtomicUsize) -> Self {
        let owner = issuer
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok();
        Self {
            owner,
            run: 0,
            status: if owner.is_some() {
                TraceStatus::Stopped
            } else {
                TraceStatus::Exhausted(TraceExhaustion::OwnerIdentity)
            },
            start_ms: 0.0,
            end_ms: 0.0,
            high_water_ms: 0.0,
            in_flight: 0,
            samples: Vec::with_capacity(512),
            long_tasks: Vec::with_capacity(512),
            dropped: DiagnosticCount::default(),
        }
    }

    /// Returns the current admission state without changing retained evidence.
    #[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
    #[must_use = "Check whether this capture can still accept data."]
    #[inline]
    pub const fn status(&self) -> TraceStatus { self.status }

    /// Returns the count of unconsumed permits for this run.
    #[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
    #[must_use = "Outstanding permits can still complete after a stop."]
    #[inline]
    pub const fn in_flight(&self) -> u32 { self.in_flight }

    /// Returns the at-most-512 retained render observations in insertion order.
    #[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
    #[must_use = "Read the retained render observations."]
    #[inline]
    pub fn samples(&self) -> &[TraceSample] { &self.samples }

    /// Returns retained `(start_ms, duration_ms)` browser long tasks in insertion order.
    #[cfg_attr(doc, doc = include_str!("timing/examples/long-tasks.md"))]
    #[must_use = "Read the retained browser long tasks."]
    #[inline]
    pub fn long_tasks(&self) -> &[(f64, f64)] { &self.long_tasks }

    /// Returns the combined saturating capacity-drop counter for both evidence lists.
    #[cfg_attr(doc, doc = include_str!("timing/examples/long-tasks.md"))]
    #[must_use = "Report capacity loss with the retained evidence."]
    #[inline]
    pub const fn dropped(&self) -> DiagnosticCount { self.dropped }

    /// Returns the exhaustion error if permanently closed, otherwise `Ok(())`.
    ///
    /// # Errors
    /// Return the latched exhaustion reason without reopening admission.
    ///
    /// After run exhaustion, new input is rejected but the last render can finish. See
    /// [`timing_last_valid_permit_finishes_after_run_id_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/timing.rs).
    const fn check_status(&self) -> Result<(), TraceError> {
        match self.status {
            TraceStatus::Exhausted(cause) => Err(TraceError::Exhausted(cause)),
            TraceStatus::Stopped | TraceStatus::Recording => Ok(()),
        }
    }

    /// Close admission at the latest accepted time using `cause`; returns its error.
    /// Retains the current run, evidence and outstanding permits for late completion.
    ///
    /// The final outstanding permit survives admission failure. See
    /// [`timing_last_in_flight_slot_finishes_after_checked_admission_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/timing.rs).
    const fn exhaust(
        &mut self,
        cause: TraceExhaustion,
    ) -> TraceError {
        self.status = TraceStatus::Exhausted(cause);
        self.end_ms = self.high_water_ms;
        TraceError::Exhausted(cause)
    }

    /// Start a fresh run at finite nonnegative `now_ms`, clamped to the prior time
    /// high-water mark. Returns `Ok(())` after clearing evidence and old permits.
    /// Invalid time preserves state; counter exhaustion closes admission permanently.
    /// A new run makes all previously issued permits stale, even if still held.
    ///
    /// # Errors
    /// Reject a nonfinite or negative start. Run counter exhaustion permanently closes admission.
    #[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
    #[inline]
    pub fn start(
        &mut self,
        now_ms: f64,
    ) -> Result<(), TraceError> {
        self.check_status()?;
        if !now_ms.is_finite() || now_ms < 0.0_f64 {
            return Err(TraceError::InvalidTime);
        }
        self.high_water_ms = self.high_water_ms.max(now_ms);
        let Some(run) = self.run.checked_add(1) else {
            return Err(self.exhaust(TraceExhaustion::RunIdentity));
        };
        self.run = run;
        self.status = TraceStatus::Recording;
        self.start_ms = self.high_water_ms;
        self.end_ms = self.start_ms;
        self.in_flight = 0;
        self.samples.clear();
        self.long_tasks.clear();
        self.dropped = DiagnosticCount::default();
        Ok(())
    }

    /// Close the run at finite nonnegative `now_ms`, clamped to the time high-water
    /// mark. Returns `Ok(())` while retaining evidence and permits; invalid time or
    /// prior exhaustion returns an error without changing state.
    ///
    /// # Errors
    /// Reject a nonfinite or negative boundary or an exhausted capture.
    #[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
    #[inline]
    pub fn stop(
        &mut self,
        now_ms: f64,
    ) -> Result<(), TraceError> {
        self.check_status()?;
        if !now_ms.is_finite() || now_ms < 0.0_f64 {
            return Err(TraceError::InvalidTime);
        }
        self.high_water_ms = self.high_water_ms.max(now_ms);
        self.end_ms = self.high_water_ms;
        self.status = TraceStatus::Stopped;
        Ok(())
    }

    /// Returns whether finite `time` in browser milliseconds lies in an existing
    /// run's inclusive interval; a recording run has no upper boundary yet.
    ///
    /// A delayed callback inside a stopped interval is eligible. See
    /// [`timing_restart_stop_and_abandon_keep_callback_accounting_explicit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/timing.rs).
    fn includes(
        &self,
        time: f64,
    ) -> bool {
        self.run != 0
            && time.is_finite()
            && time >= self.start_ms
            && (self.status == TraceStatus::Recording || time <= self.end_ms)
    }

    /// Returns a unique consumable permit for `input_ms` inside the current run.
    /// Admission also permits late input timestamps inside a stopped interval.
    /// Outside/nonfinite input returns `OutsideRun`; checked count exhaustion closes
    /// admission. Dropping a permit does not release its slot: finish or abandon it.
    ///
    /// # Errors
    /// Reject timestamps outside the interval or exhausted owner, run or outstanding count.
    #[cfg_attr(doc, doc = include_str!("timing/examples/run.md"))]
    #[inline]
    pub fn begin(
        &mut self,
        input_ms: f64,
    ) -> Result<TracePermit, TraceError> {
        self.check_status()?;
        if !self.includes(input_ms) {
            return Err(TraceError::OutsideRun);
        }
        self.high_water_ms = self.high_water_ms.max(input_ms);
        let Some(in_flight) = self.in_flight.checked_add(1) else {
            return Err(self.exhaust(TraceExhaustion::InFlight));
        };
        self.in_flight = in_flight;
        // A recording run can exist only after checked owner admission.
        let owner = self
            .owner
            .ok_or(TraceError::Exhausted(TraceExhaustion::OwnerIdentity))?;
        Ok(TracePermit {
            owner,
            run: self.run,
            input_ms,
            consumed: OnceLock::new(),
        })
    }

    /// Consume `permit` and decrement its outstanding slot, returning `Ok(())`.
    /// Returns `StalePermit` without mutation for a foreign, obsolete or consumed
    /// permit. Current permits remain consumable after stopping/exhaustion.
    ///
    /// # Errors
    /// Reject a foreign, obsolete or previously consumed permit before decrementing the count.
    ///
    /// A foreign permit cannot consume another outstanding slot. See
    /// [`timing_duplicate_and_foreign_owner_permits_cannot_complete_other_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/timing.rs).
    fn complete(
        &mut self,
        permit: &TracePermit,
    ) -> Result<(), TraceError> {
        if self.owner != Some(permit.owner) || self.run != permit.run || self.in_flight == 0 {
            return Err(TraceError::StalePermit);
        }
        permit.consumed.set(()).map_err(|()| TraceError::StalePermit)?;
        self.in_flight = self.in_flight.strict_sub(1);
        Ok(())
    }

    /// Cancellation/error path for a still-live run. Late completion is stale.
    /// Consumes `permit` without recording evidence; returns `StalePermit` if its
    /// owner/run/slot is no longer valid. Does not require active recording.
    ///
    /// # Errors
    /// Reject a stale permit without consuming another input.
    #[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
    #[inline]
    pub fn abandon(
        &mut self,
        permit: &mut TracePermit,
    ) -> Result<(), TraceError> {
        self.complete(permit)
    }

    /// Consume `permit`, then validate and record `sample`; returns `Ok(())` for
    /// accepted or capacity-dropped evidence. Invalid time returns `InvalidTime`
    /// after consuming the permit; stale permits return before mutation. Timestamp
    /// equality/order and nonnegative finite duration are checked, not view counts.
    /// After 512 samples, increment the drop counter instead of extending storage.
    ///
    /// # Errors
    /// Reject stale ownership first. Invalid timestamps consume the valid permit without adding evidence.
    #[cfg_attr(doc, doc = include_str!("timing/examples/permit.md"))]
    #[inline]
    pub fn finish(
        &mut self,
        permit: &mut TracePermit,
        sample: TraceSample,
    ) -> Result<(), TraceError> {
        self.complete(permit)?;
        // Exact timestamp echo. Signed zero denotes the same instant, and NaN is unordered.
        if sample.input_ms.partial_cmp(&permit.input_ms) != Some(TimeOrder::Equal)
            || !self.includes(sample.input_ms)
            || !sample.canvas_ms.is_finite()
            || sample.canvas_ms < sample.input_ms
            || !sample.presentation_boundary_ms.is_finite()
            || sample.presentation_boundary_ms < sample.canvas_ms
            || !sample.render_ms.is_finite()
            || sample.render_ms < 0.0_f64
        {
            return Err(TraceError::InvalidTime);
        }
        if self.samples.len() == 512 {
            self.dropped.increment();
        } else {
            self.samples.push(sample);
        }
        Ok(())
    }

    /// Record finite nonnegative `duration_ms` for in-run `start_ms`; returns
    /// `Ok(())` even when the 512-entry limit drops it. Outside-run/nonfinite start,
    /// invalid duration or exhausted admission returns an error without insertion.
    ///
    /// # Errors
    /// Reject exhaustion, a start outside the run or a negative or nonfinite duration.
    #[cfg_attr(doc, doc = include_str!("timing/examples/long-tasks.md"))]
    #[inline]
    pub fn record_long_task(
        &mut self,
        start_ms: f64,
        duration_ms: f64,
    ) -> Result<(), TraceError> {
        self.check_status()?;
        if !self.includes(start_ms) {
            return Err(TraceError::OutsideRun);
        }
        if !duration_ms.is_finite() || duration_ms < 0.0_f64 {
            return Err(TraceError::InvalidTime);
        }
        if self.long_tasks.len() == 512 {
            self.dropped.increment();
        } else {
            self.long_tasks.push((start_ms, duration_ms));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
/// Millisecond playback clock that never moves backward within one instance.
#[cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
pub struct Playback {
    /// Last emitted playback position in whole milliseconds, saturating at `u64::MAX`.
    sample: u64,
    /// Optional `(browser_start_ms, playback_start_ms)` while running.
    anchor: Option<(f64, u64)>,
}

impl Playback {
    /// Returns a paused clock positioned at `sample` whole playback milliseconds.
    #[cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
    #[must_use = "Keep the playback clock to preserve its time origin."]
    #[inline]
    pub const fn new(sample: u64) -> Self { Self { sample, anchor: None } }

    /// Anchor a paused clock at finite nonnegative browser `now_ms`; invalid time
    /// or an already-running clock leaves state unchanged.
    #[cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
    #[inline]
    pub fn start(
        &mut self,
        now_ms: f64,
    ) {
        if self.anchor.is_none() && now_ms.is_finite() && now_ms >= 0.0_f64 {
            self.anchor = Some((now_ms, self.sample));
        }
    }

    /// Returns the latest playback milliseconds at browser `now_ms`, advancing by
    /// truncated elapsed milliseconds with saturation. Paused, nonfinite or backward
    /// observations retain the previous sample instead of reversing playback.
    #[cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
    #[inline]
    pub fn sample(
        &mut self,
        now_ms: f64,
    ) -> u64 {
        if let Some((anchor, base)) = self.anchor
            && now_ms.is_finite()
            && now_ms >= anchor
        {
            // Both timestamps are finite and nonnegative, with now at or after the anchor.
            // Only an elapsed value beyond u64 can fail this truncating conversion.
            let elapsed = (now_ms - anchor).to_u64().unwrap_or(u64::MAX);
            self.sample = self.sample.max(base.saturating_add(elapsed));
        }
        self.sample
    }

    /// Sample browser `now_ms`, clear the running anchor and return playback milliseconds.
    /// Invalid/backward time preserves the last sample but still pauses playback.
    #[cfg_attr(doc, doc = include_str!("timing/examples/playback.md"))]
    #[inline]
    pub fn pause(
        &mut self,
        now_ms: f64,
    ) -> u64 {
        let sample = self.sample(now_ms);
        self.anchor = None;
        sample
    }
}

#[cfg(test)]
/// Counter-exhaustion regressions using private state to reach otherwise impractical limits.
mod tests {
    use super::{AtomicUsize, Ordering, Playback, TraceCapture, TraceError, TraceExhaustion, TraceSample, TraceStatus};
    use crate::fixture_checks::{Checked as _, check_eq};

    /// Returns a valid one-widget trace at input/submission/opportunity times 1/2/3 ms.
    ///
    /// A mismatched timestamp consumes the slot without storing the sample. See
    /// [`exact_echo_accepts_signed_zero_and_consumes_a_neighbor_mismatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/timing.rs).
    fn sample() -> TraceSample {
        TraceSample {
            input_ms: 1.0,
            canvas_ms: 2.0,
            presentation_boundary_ms: 3.0,
            render_ms: 1.0,
            widgets: 1,
            views: 1,
            warning_preview: false,
        }
    }

    /// Assert a last live permit survives run-ID exhaustion, while all new starts fail.
    ///
    /// # Errors
    /// Return the first unexpected admission, status, permit or evidence count.
    #[test]
    fn timing_last_valid_permit_finishes_after_run_id_exhaustion() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        trace.run = u64::MAX;
        let mut permit = trace.begin(1.0).checked()?;
        check_eq!(
            trace.start(2.0),
            Err(TraceError::Exhausted(TraceExhaustion::RunIdentity))
        );
        check_eq!(trace.status(), TraceStatus::Exhausted(TraceExhaustion::RunIdentity));
        check_eq!(
            trace.begin(1.0).err(),
            Some(TraceError::Exhausted(TraceExhaustion::RunIdentity))
        );
        trace.finish(&mut permit, sample()).checked()?;
        check_eq!(trace.in_flight(), 0);
        check_eq!(trace.samples().len(), 1);
        check_eq!(
            trace.start(4.0),
            Err(TraceError::Exhausted(TraceExhaustion::RunIdentity))
        );
        Ok(())
    }

    /// Assert in-flight saturation closes admission but still permits prior completion.
    ///
    /// # Errors
    /// Return the first unexpected admission, status, permit or evidence count.
    #[test]
    fn timing_last_in_flight_slot_finishes_after_checked_admission_exhaustion() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        trace.in_flight = u32::MAX - 1;
        let mut permit = trace.begin(1.0).checked()?;
        check_eq!(trace.in_flight(), u32::MAX);
        check_eq!(
            trace.begin(1.0).err().checked()?,
            TraceError::Exhausted(TraceExhaustion::InFlight)
        );
        trace.finish(&mut permit, sample()).checked()?;
        check_eq!(trace.in_flight(), u32::MAX - 1);
        check_eq!(trace.status(), TraceStatus::Exhausted(TraceExhaustion::InFlight));
        Ok(())
    }

    /// Assert owner allocation stops before wrap and never aliases an old owner.
    ///
    /// # Errors
    /// Return the first unexpected admission, status, permit or evidence count.
    #[test]
    fn timing_private_owner_issuer_exhaustion_never_wraps_or_mints_aliases() -> Result<(), String> {
        let issuer = AtomicUsize::new(usize::MAX - 1);
        let live = TraceCapture::with_issuer(&issuer);
        check_eq!(live.status(), TraceStatus::Stopped);
        let mut exhausted = TraceCapture::with_issuer(&issuer);
        check_eq!(
            exhausted.start(0.0),
            Err(TraceError::Exhausted(TraceExhaustion::OwnerIdentity))
        );
        check_eq!(issuer.load(Ordering::Relaxed), usize::MAX);
        Ok(())
    }

    /// Timestamp comparison is exact except for the two encodings of zero.
    ///
    /// # Errors
    /// Return an error if a neighboring timestamp matches, zero fails or an invalid echo leaves the permit live.
    #[test]
    fn exact_echo_accepts_signed_zero_and_consumes_a_neighbor_mismatch() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        let mut zero = trace.begin(-0.0).checked()?;
        trace
            .finish(
                &mut zero,
                TraceSample {
                    input_ms: 0.0,
                    ..sample()
                },
            )
            .checked()?;
        let mut next = trace.begin(1.0).checked()?;
        let changed = TraceSample {
            input_ms: 1.0_f64.next_up(),
            ..sample()
        };
        check_eq!(trace.finish(&mut next, changed), Err(TraceError::InvalidTime));
        check_eq!(trace.abandon(&mut next), Err(TraceError::StalePermit));
        check_eq!(trace.samples().len(), 1);
        check_eq!(trace.in_flight(), 0);
        Ok(())
    }

    /// The last representable millisecond below 2^64 is exactly 2048 ticks below that limit.
    ///
    /// # Errors
    /// Return an error on rounding to a future tick, premature saturation or wraparound.
    #[test]
    fn playback_truncates_fractional_and_saturates_out_of_range_elapsed_time() -> Result<(), String> {
        let mut clock = Playback::new(0);
        clock.start(0.0);
        check_eq!(clock.sample(1.0_f64.next_down()), 0);
        check_eq!(clock.sample(1.0), 1);
        let boundary = f64::from_bits(0x43F0_0000_0000_0000);
        check_eq!(clock.sample(boundary.next_down()), u64::MAX - 2047);
        check_eq!(clock.sample(boundary), u64::MAX);
        Ok(())
    }
}
