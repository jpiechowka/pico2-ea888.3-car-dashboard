#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Trace-capability, bounded evidence and monotonic playback regressions without a browser clock.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Trace-capability, bounded evidence and monotonic playback regressions without a browser clock.
    use dashboard_configurator::timing::{Playback, TraceCapture, TraceError, TraceSample, TraceStatus};

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns a two-widget observation submitted 1 ms and presented 2 ms after `input`.
    fn trace_sample(input: f64) -> TraceSample {
        TraceSample {
            input_ms: input,
            canvas_ms: input + 1.0,
            presentation_boundary_ms: input + 2.0,
            render_ms: 1.0,
            widgets: 2,
            views: 1,
            warning_preview: false,
        }
    }

    #[test]
    /// Assert duplicate/foreign permits cannot consume another callback's outstanding slot.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn timing_duplicate_and_foreign_owner_permits_cannot_complete_other_work() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        let mut first = trace.begin(1.0).checked()?;
        let mut second = trace.begin(2.0).checked()?;
        check_eq!(trace.in_flight(), 2);
        trace.finish(&mut first, trace_sample(1.0)).checked()?;
        check_eq!(
            trace.finish(&mut first, trace_sample(1.0)),
            Err(TraceError::StalePermit)
        );
        check_eq!(trace.in_flight(), 1);
        let mut replacement = TraceCapture::default();
        replacement.start(0.0).checked()?;
        let mut foreign = replacement.begin(2.0).checked()?;
        check_eq!(
            trace.finish(&mut foreign, trace_sample(2.0)),
            Err(TraceError::StalePermit)
        );
        check_eq!(trace.in_flight(), 1);
        replacement.abandon(&mut foreign).checked()?;
        trace.finish(&mut second, trace_sample(2.0)).checked()?;
        check_eq!(trace.in_flight(), 0);
        check_eq!(trace.samples().len(), 2);

        Ok(())
    }

    #[test]
    /// Assert restart invalidates old permits, stop allows in-range late evidence and abandon is single-use.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn timing_restart_stop_and_abandon_keep_callback_accounting_explicit() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        let mut old = trace.begin(1.0).checked()?;
        trace.start(10.0).checked()?;
        let mut current = trace.begin(11.0).checked()?;
        check_eq!(trace.finish(&mut old, trace_sample(1.0)), Err(TraceError::StalePermit));
        check_eq!(trace.in_flight(), 1);
        trace.stop(12.0).checked()?;
        check_eq!(trace.status(), TraceStatus::Stopped);
        trace.finish(&mut current, trace_sample(11.0)).checked()?;
        let mut queued_before_stop = trace.begin(11.5).checked()?;
        check_eq!(trace.begin(13.0).err().checked()?, TraceError::OutsideRun);
        trace.abandon(&mut queued_before_stop).checked()?;
        check_eq!(trace.abandon(&mut queued_before_stop), Err(TraceError::StalePermit));
        check_eq!(trace.in_flight(), 0);

        Ok(())
    }

    #[test]
    /// Assert invalid timestamps do not create evidence and a rejected completion still consumes its permit.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn timing_invalid_sample_finishes_permit_without_inventing_evidence() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        check_eq!(trace.start(f64::NAN), Err(TraceError::InvalidTime));
        trace.start(10.0).checked()?;
        for value in [f64::NAN, f64::INFINITY, 9.0_f64] {
            check_eq!(trace.begin(value).err().checked()?, TraceError::OutsideRun);
        }
        let mut permit = trace.begin(11.0).checked()?;
        let mut invalid = trace_sample(11.0);
        invalid.canvas_ms = f64::NAN;
        check_eq!(trace.finish(&mut permit, invalid), Err(TraceError::InvalidTime));
        check_eq!(trace.in_flight(), 0);
        check!(trace.samples().is_empty());

        Ok(())
    }

    #[test]
    /// Assert render/long-task capacities are independent and all overflow shares one drop count.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn timing_sample_and_long_task_limits_are_independent() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        for n in 0_i32..513_i32 {
            let input = f64::from(n);
            let mut permit = trace.begin(input).checked()?;
            trace.finish(&mut permit, trace_sample(input)).checked()?;
        }
        check_eq!(trace.samples().len(), 512);
        check_eq!(trace.dropped().value, 1);
        for n in 0_i32..513_i32 {
            trace.record_long_task(f64::from(n), 25.0).checked()?;
        }
        check_eq!(trace.long_tasks().len(), 512);
        check_eq!(trace.samples().len(), 512);
        check_eq!(trace.dropped().value, 2);
        check_eq!(trace.in_flight(), 0);

        Ok(())
    }

    #[test]
    /// Assert exported evidence preserves timings/counters while omitting the live owner capability.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn timing_export_keeps_sample_shape_and_exposes_no_owner_authority() -> Result<(), String> {
        let mut trace = TraceCapture::default();
        trace.start(0.0).checked()?;
        let mut permit = trace.begin(1.0).checked()?;
        trace.finish(&mut permit, trace_sample(1.0)).checked()?;
        let json = serde_json::to_value(&trace).checked()?;
        check_eq!(json.get("id").checked()?.as_u64(), Some(1));
        check_eq!(
            json.get("samples")
                .checked()?
                .get(0)
                .checked()?
                .get("canvas_ms")
                .checked()?
                .as_f64(),
            Some(2.0_f64)
        );
        check!(json.get("owner").is_none());
        check_eq!(json.get("in_flight").checked()?.as_u64(), Some(0));
        check_eq!(*json.get("status").checked()?, "Recording");

        Ok(())
    }

    #[test]
    /// Assert identical elapsed playback across sampling intervals, pauses and resumed anchors.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn elapsed_time_dropped_frames_pause_and_restart_do_not_depend_on_fps() -> Result<(), String> {
        for interval in [1, 14, 25, 50, 1000] {
            let mut clock = Playback::new(118_000);
            clock.start(10.0);
            for time in (10_i32..3_010_i32).step_by(interval) {
                check_eq!(
                    clock.sample(f64::from(time)),
                    118_000 + u64::try_from(time - 10_i32).checked()?
                );
            }
            check_eq!(clock.pause(3010.75), 121_000);
            check_eq!(clock.sample(99_000.0), 121_000);
            clock.start(100_000.0);
            check_eq!(clock.sample(130_123.5), 151_123);
        }

        Ok(())
    }

    #[test]
    /// Assert nonfinite/backward observations preserve time and large elapsed advances saturate.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_clock_rollback_and_overflow_never_rewind_or_wrap() -> Result<(), String> {
        let mut clock = Playback::new(1);
        clock.start(f64::NAN);
        check_eq!(clock.sample(200.0), 1);
        clock.start(1000.0);
        check_eq!(clock.sample(1005.0), 6);
        for value in [f64::NAN, f64::INFINITY, -1.0_f64, 999.0_f64] {
            check_eq!(clock.sample(value), 6);
        }
        check_eq!(clock.sample(1006.0), 7);
        let mut end = Playback::new(u64::MAX - 1);
        end.start(1.0);
        check_eq!(end.sample(999.0), u64::MAX);

        Ok(())
    }

    #[test]
    /// Assert repeated Play, jitter and invalid pause timestamps cannot re-anchor or rewind playback.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn jitter_repeated_start_and_invalid_pause_keep_deterministic_elapsed_time() -> Result<(), String> {
        for step in [1, 3, 16, 17, 33, 50, 250, 1000] {
            let mut clock = Playback::new(42);
            clock.start(100.25);
            for time in (101_i32..10_000_i32).step_by(step) {
                clock.start(f64::from(time)); // repeated Play cannot re-anchor an active run
                let expected = 42 + u64::try_from(time - 101_i32).checked()?;
                check_eq!(clock.sample(f64::from(time)), expected);
                check_eq!(clock.sample(f64::NEG_INFINITY), expected);
                check_eq!(clock.sample(f64::NAN), expected);
                check_eq!(clock.sample(f64::from(time) - 50.0), expected); // clock rewind never rewinds the sample
            }
            check_eq!(clock.pause(10_100.25), 10_042);
            check_eq!(clock.pause(f64::NAN), 10_042);
            clock.start(f64::INFINITY);
            clock.start(-0.1);
            check_eq!(clock.sample(20_000.0), 10_042);
            clock.start(20_000.5);
            check_eq!(clock.pause(20_010.5), 10_052);
        }

        Ok(())
    }
}
