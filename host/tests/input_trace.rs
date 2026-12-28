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
//! Software input provenance through consumption, obscuration and completed frame publication.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check correlation between input consumption and visible completed feedback.
    use dashboard_host_validation::input_trace::{InputTracker, Observation};

    use super::checks::{Checked as _, check, check_eq};

    /// Warning-only pixel changes cannot claim unrelated input latency, and obscured events cannot leak into later
    /// frames.
    ///
    /// # Errors
    /// Returns an error on an input latency attributed to an unrelated visible alarm.
    #[test]
    fn visible_warning_without_feedback_excludes_unrelated_input_damage() -> Result<(), String> {
        use dashboard_host_validation::AlignedFrame;
        use dashboard_host_validation::acquisition::AcquisitionModel;
        use dashboard_host_validation::dashboard::Overlay;
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
        let mut model = AcquisitionModel::demo();
        for at in [0, 500, 1000] {
            check!(model.ingest_batch([1.0, 140.0, 120.0, 130.0, 70.0, 1100.0, 11.0, 1.3], at));
        }
        let alerts = model.snapshot().alerts_at(1000);
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for (frame, blink) in frames.iter_mut().zip([true, false]) {
            let overlay = Overlay::prioritize(None, alerts, blink).checked()?;
            check!(matches!(overlay, Overlay::Critical(_, _)));
            overlay.draw(&mut St7789Renderer::new(&mut frame.0));
        }
        check!(frames[0].0 != frames[1].0, "alert blink produces unrelated damage");
        let mut tracker = InputTracker::new();
        check!(tracker.consume(Observation::new(1, 51).checked()?, 52));
        tracker.exclude_obscured(alerts.priority().is_some());
        let completed = FrameTrace::finish(
            FrameToken {
                buffer: BufferId::First,
                sequence: 1,
            },
            RenderTrace {
                input: tracker.submitted(),
                ..RenderTrace::instant(60)
            },
            70,
            80,
            153_600,
        )
        .checked()?;
        check_eq!(completed.input_age_us(), None);
        check_eq!(tracker.counters().obscured_events, 1);
        tracker.exclude_obscured(false);
        check!(
            tracker.submitted().is_none(),
            "hidden press cannot leak into a later frame"
        );
        check!(tracker.consume(Observation::new(90, 140).checked()?, 141));
        tracker.exclude_obscured(false);
        check_eq!(tracker.submitted().checked()?.observed_us, 90);
        Ok(())
    }

    /// Coalescing retains oldest observation/latest acceptance and consumption, with monotonic IDs and explicit discard
    /// counters.
    ///
    /// # Errors
    /// Returns an error on loss of the oldest observation or conflation of independent batches.
    #[test]
    fn batches_keep_oldest_observation_and_distinct_consumption_identity() -> Result<(), String> {
        let earlier = Observation::new(10, 60).checked()?;
        let later = Observation::new(30, 80).checked()?;
        let mut tracker = InputTracker::new();
        check!(tracker.consume(earlier, 70));
        check!(!tracker.consume(later, 79));
        check!(tracker.consume(later, 90));
        let pending = tracker.pending().checked()?;
        check_eq!((pending.first_id, pending.last_id, pending.events), (1, 2, 2));
        check_eq!(
            (pending.observed_us, pending.accepted_us, pending.consumed_us),
            (10, 80, 90)
        );
        tracker.maintenance_gap();
        check_eq!(tracker.pending(), Some(pending));
        check_eq!(tracker.submitted(), Some(pending));
        check!(tracker.submitted().is_none());
        check!(tracker.consume(earlier, 100));
        check_eq!(tracker.pending().checked()?.first_id, 3);
        tracker.no_damage();
        check!(tracker.pending().is_none());
        check_eq!(tracker.counters().no_damage_events, 1);
        tracker.ignore(4);
        check_eq!(tracker.counters().ignored_events, 4);
        check_eq!(tracker.counters().invalid, 1);
        Ok(())
    }

    /// Invalid timestamp order/backward consumption leaves pending metadata intact, including at u64 saturation
    /// boundaries.
    ///
    /// # Errors
    /// Returns an error on an invalid timestamp or event count that mutates retained input evidence.
    #[test]
    fn malformed_and_regressed_metadata_never_changes_pending_trace() -> Result<(), String> {
        check!(Observation::new(2, 1).is_none());
        let mut tracker = InputTracker::new();
        check!(tracker.consume(Observation::new(2, 3).checked()?, 10));
        let before = tracker.pending();
        check!(!tracker.consume(Observation::new(1, 2).checked()?, 9));
        check_eq!(tracker.pending(), before);
        check!(tracker.consume(Observation::new(u64::MAX, u64::MAX).checked()?, u64::MAX));
        check_eq!(tracker.pending().checked()?.consumed_us, u64::MAX);
        Ok(())
    }

    /// Applied reset provenance joins current input without contaminating older frames; impossible timing/zero transfer
    /// fails admission.
    ///
    /// # Errors
    /// Returns an error on a reset receipt associated with a later input than its original consumption.
    #[test]
    fn reset_acknowledgement_keeps_original_consumption_and_old_completions_stay_separate() -> Result<(), String> {
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
        let mut tracker = InputTracker::new();
        let before_reset = RenderTrace::instant(0);
        let reset = Observation::new(10, 60).checked()?;
        check!(tracker.consume(Observation::new(70, 70).checked()?, 80));
        check!(tracker.apply(reset, 61, 100));
        let trace = tracker.submitted().checked()?;
        check_eq!((trace.observed_us, trace.consumed_us), (10, 80));
        let old = FrameTrace::finish(
            FrameToken {
                buffer: BufferId::First,
                sequence: 1,
            },
            before_reset,
            1,
            150,
            2,
        )
        .checked()?;
        check_eq!(old.input_age_us(), None);
        let rendered = RenderTrace {
            input: Some(trace),
            ..RenderTrace::instant(110)
        };
        let completed = FrameTrace::finish(
            FrameToken {
                buffer: BufferId::Second,
                sequence: 2,
            },
            rendered,
            151,
            200,
            2,
        )
        .checked()?;
        check_eq!(completed.input_age_us(), Some(190));
        check_eq!(completed.input_after_consume_us(), Some(120));
        check!(
            FrameTrace::finish(
                completed.token(),
                RenderTrace {
                    start_us: 79,
                    ..rendered
                },
                151,
                200,
                2
            )
            .is_err()
        );
        check!(FrameTrace::finish(completed.token(), rendered, 151, 200, 0).is_err());
        Ok(())
    }
}
