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
//! Measurement-timed statistics and sparse graph history, independent of rendering cadence.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check time, sample history or peak state against the recorded scenarios.
    use core::iter;

    use dashboard_host_validation::sensor_state::{GRAPH_HISTORY_SIZE, PeakMode, SensorState};

    use super::checks::{Checked as _, check, check_eq};

    /// Render ticks create no samples; graph and average windows use their distinct measurement deadlines.
    ///
    /// # Panics
    /// Fails if render ticks add samples or alter measurement-based graph or mean deadlines.
    #[test]
    fn sampling_uses_measurement_timestamps_and_never_replays_render_ticks() {
        let mut state = SensorState::new();
        assert!(state.update_at(10.0, false, 0));
        for now in (0..2_000).step_by(17) {
            state.tick(now);
        }
        assert_eq!(state.get_average(), Some(10.0));
        assert_eq!(state.history().count(), 1);

        assert!(state.update_at(20.0, false, 1_999));
        assert_eq!(state.history().count(), 1);
        assert!(state.update_at(30.0, false, 2_000));
        assert_eq!(state.history().count(), 2);
        assert_eq!(state.get_average(), Some(10.0));
        assert!(state.update_at(40.0, false, 4_999));
        assert!(state.update_at(50.0, false, 5_000));
        assert_eq!(state.get_average(), Some(30.0));
    }

    /// Duplicate/reversed times and nonfinite values cannot alter history, average or peak highlighting.
    ///
    /// # Errors
    /// Returns unexpected sample admission or a change to retained history or peak state.
    #[test]
    fn duplicate_regressed_and_nonfinite_samples_do_not_change_history_or_peak() -> Result<(), String> {
        let mut state = SensorState::new();
        check!(state.update_at(-20.0, false, 100));
        check!(!state.update_at(90.0, true, 100));
        check!(!state.update_at(90.0, true, 99));
        check!(!state.update_at(f32::NAN, true, 101));
        check!(!state.update_at(f32::INFINITY, true, 102));
        check!(!state.update_at(f32::NEG_INFINITY, true, 103));
        check_eq!(state.get_average(), Some(-20.0));
        let count = state.history().count();
        let (min, max) = state.history().bounds().checked()?;
        check_eq!((count, min, max), (1, -20.0, -20.0));
        check!(!state.is_new_peak());
        check!(state.update_at(-21.0, false, 200));
        Ok(())
    }

    /// Peak highlighting expires after 750 elapsed milliseconds and explicit reset clears it immediately.
    ///
    /// # Panics
    /// Fails if peak expiry ignores elapsed time or survives reset.
    #[test]
    fn peak_hold_uses_elapsed_time_and_reset_clears_it() {
        let mut state = SensorState::new();
        assert!(state.update_at(1.0, true, 100));
        state.tick(849);
        assert!(state.is_new_peak());
        state.tick(850);
        assert!(!state.is_new_peak());
        assert!(state.update_at(2.0, true, 900));
        assert!(state.is_new_peak());
        state.reset_peak();
        assert!(!state.is_new_peak());
        state.tick(1_000);
        assert!(!state.is_new_peak());
    }

    /// Full graph wrap evicts the oldest negative minimum and recomputes bounds from retained values.
    ///
    /// # Errors
    /// Returns rejected samples or a negative minimum retained after eviction.
    #[test]
    fn graph_wrap_recalculates_negative_minimum_after_eviction() -> Result<(), String> {
        let mut state = SensorState::new();
        for index in 0..GRAPH_HISTORY_SIZE {
            let value = if index == 0 {
                -30.0
            } else if index == 59 {
                50.0
            } else {
                -10.0
            };
            check!(state.update_at(value, false, u64::try_from(index).checked()? * 2_000));
        }
        check_eq!(
            (state.history().count(), state.history().bounds()),
            (60, Some((-30.0, 50.0)))
        );
        check!(state.update_at(0.0, false, 120_000));
        check_eq!(
            (state.history().count(), state.history().bounds()),
            (60, Some((-10.0, 50.0)))
        );
        check_eq!(state.history().iter().last().checked()?.1, Some(0.0));
        Ok(())
    }

    /// The sixty-sample average evicts its oldest outlier without changing capacity.
    ///
    /// # Panics
    /// Fails if the mean or window capacity differs after the oldest value leaves.
    #[test]
    fn average_wrap_evicts_the_oldest_sample_without_changing_capacity() {
        let mut state = SensorState::new();
        for index in 0..60 {
            let value = if index == 0 { 100.0 } else { 1.0 };
            assert!(state.update_at(value, false, index * 5_000));
        }
        assert_eq!(state.get_average(), Some(159.0 / 60.0));
        assert!(state.update_at(1.0, false, 300_000));
        assert_eq!(state.get_average(), Some(1.0));
    }

    /// Long gaps fabricate no samples; individual resets clear and immediately rearm each statistics window.
    ///
    /// # Panics
    /// Fails if an elapsed gap fabricates samples or a reset retains prior window contents.
    #[test]
    fn long_gaps_do_not_fabricate_samples_and_resets_restart_each_window() {
        let mut state = SensorState::new();
        assert!(state.update_at(1.0, true, 1));
        assert!(state.update_at(3.0, false, 100_001));
        assert_eq!(state.get_average(), Some(2.0));
        assert_eq!(state.history().count(), 2);
        state.reset_average();
        state.reset_graph();
        state.reset_peak();
        assert_eq!(state.get_average(), None);
        assert_eq!(state.history().count(), 0);
        assert!(!state.is_new_peak());
        assert!(state.update_at(5.0, false, 100_002));
        assert_eq!(state.get_average(), Some(5.0));
        assert_eq!(state.history().count(), 1);
    }

    /// Replays fixed 100 ms measurements with ordered millisecond `render_ticks` interleaved before samples.
    ///
    /// Returns final average, valid graph values, trend direction and peak flag at 10 seconds.
    /// Ticks after the final sample are ignored. Each whole second supplies ten equal observations.
    ///
    /// # Panics
    /// Fails if any deterministic 100 ms sample is rejected.
    fn replay_with_render_ticks(render_ticks: &[u64]) -> (Option<f32>, Vec<f32>, Option<bool>, bool) {
        let mut state = SensorState::new();
        let mut pending = render_ticks.iter().copied().peekable();
        for (step, value) in (0_u8..=100).zip((0_u8..=10).flat_map(|whole| iter::repeat_n(f32::from(whole), 10))) {
            let sample_ms = u64::from(step) * 100;
            while let Some(at) = pending.next_if(|at| *at <= sample_ms) {
                state.tick(at);
            }
            assert!(state.update_at(value, sample_ms == 9_600, sample_ms));
        }
        state.tick(10_000);
        let graph = state.history().iter().filter_map(|(_, value)| value).collect();
        (state.get_average(), graph, state.get_trend(), state.is_new_peak())
    }

    /// Regular and irregular render schedules produce identical statistics from the same timestamped samples.
    ///
    /// # Errors
    /// Returns a scheduling failure or different mean, graph, trend or peak after replay.
    #[test]
    fn identical_timestamped_trace_is_independent_of_render_schedule() -> Result<(), String> {
        let baseline: Vec<u64> = (0..=10_000).step_by(50).collect();
        let expected = replay_with_render_ticks(&baseline);
        for interval in [17, 25, 50] {
            let schedule: Vec<u64> = (0..=10_000).step_by(interval).collect();
            check_eq!(replay_with_render_ticks(&schedule), expected);
        }
        let mut irregular = vec![0];
        while *irregular.last().checked()? < 10_000 {
            let next = irregular.last().checked()? + if irregular.len().is_multiple_of(3) { 137 } else { 7 };
            irregular.push(next);
        }
        check_eq!(replay_with_render_ticks(&irregular), expected);
        Ok(())
    }

    /// Trend eligibility uses elapsed windows and channel thresholds; invalid thresholds yield no initial trend.
    ///
    /// # Panics
    /// Fails if trend direction ignores the elapsed window or the channel threshold.
    #[test]
    fn trend_uses_elapsed_windows_and_channel_threshold() {
        let mut sensitive = SensorState::with_trend_threshold(0.05);
        let mut conservative = SensorState::with_trend_threshold(0.5);
        for at_ms in (0..=6_000).step_by(200) {
            let value = if at_ms > 4_000 { 1.2 } else { 1.0 };
            assert!(sensitive.update_at(value, false, at_ms));
            assert!(conservative.update_at(value, false, at_ms));
        }
        assert_eq!(sensitive.get_trend(), Some(true));
        assert_eq!(conservative.get_trend(), None);
        assert_eq!(SensorState::with_trend_threshold(f32::NAN).get_trend(), None);
    }

    /// Late peak samples and reversed ticks cannot resurrect already-expired highlights.
    ///
    /// # Panics
    /// Fails if an earlier tick or delayed sample resurrects an expired highlight.
    #[test]
    fn old_tick_and_late_peak_do_not_resurrect_expired_highlight() {
        let mut state = SensorState::new();
        assert!(state.update_at(1.0, false, 100));
        state.tick(1_000);
        assert!(state.update_at(2.0, true, 200));
        assert!(!state.is_new_peak());
        state.tick(300);
        assert!(!state.is_new_peak());
        assert!(state.update_at(3.0, true, 1_001));
        assert!(state.is_new_peak());
        state.tick(1_751);
        assert!(!state.is_new_peak());
    }

    /// Each graph bucket keeps its latest observation and expires after a full window without new samples.
    ///
    /// # Errors
    /// Returns a missing bucket, incorrect last value or late expiry without further samples.
    #[test]
    fn timed_bucket_keeps_last_observation_and_expires_without_samples() -> Result<(), String> {
        let mut state = SensorState::new();
        check!(state.update_at(1.0, false, 0));
        check!(state.update_at(2.0, false, 100));
        check_eq!(
            state.history().bounds().checked()?.1.to_bits(),
            2.0_f32.to_bits(),
            "last observation in bucket"
        );
        state.tick(120_000);
        check_eq!(state.history().count(), 0, "no held points after a full window");
        Ok(())
    }

    use dashboard_host_validation::history::History;

    /// Bucket boundaries retain explicit gaps; faults/recovery and duration changes do not invent intermediate points.
    ///
    /// # Errors
    /// Returns unexpected gap, fault recovery, bucket placement or duration reset state.
    #[test]
    fn bucket_boundaries_sparse_gaps_fault_recovery_and_duration_reset() -> Result<(), String> {
        let mut history = History::new(10);
        history.observe(1.0, 0);
        history.observe(2.0, 166);
        history.observe(3.0, 167);
        check_eq!(
            history.view().iter().collect::<Vec<_>>(),
            [(0, Some(2.0)), (167, Some(3.0))]
        );
        history.observe(4.0, 500);
        check_eq!(
            history.view().iter().collect::<Vec<_>>(),
            [(0, Some(2.0)), (167, Some(3.0)), (334, None), (500, Some(4.0))]
        );
        history.invalidate(501);
        history.observe(5.0, 502);
        check_eq!(history.view().iter().last(), Some((500, Some(5.0))));
        check_eq!(history.view().point(58).checked()?.1, None);
        history.observe(99.0, 502);
        check_eq!(history.view().bounds(), Some((2.0, 5.0)));
        history.set_duration(900);
        check_eq!(history.view().bounds(), None);
        check_eq!(history.view().duration_seconds(), 900);
        Ok(())
    }

    /// Same-bucket recovery sacrifices the preceding point to expose a gap; replay cannot refill a new fault.
    ///
    /// # Panics
    /// Fails if recovery in the same bucket loses more than the preceding point.
    #[test]
    fn fault_then_recovery_in_same_bucket_sacrifices_preceding_point_only() {
        let mut history = History::new(10);
        history.observe(1.0, 0);
        history.observe(2.0, 167);
        history.observe(3.0, 334);
        history.invalidate(335);
        history.observe(4.0, 336);
        assert_eq!(
            history.view().iter().collect::<Vec<_>>(),
            [(0, Some(1.0)), (167, None), (334, Some(4.0))]
        );
        history.invalidate(337);
        history.observe(9.0, 336); // Duplicate cannot repopulate a fault.
        assert_eq!(history.view().count(), 1);
    }

    /// Preset/custom durations and u64 clock extremes match a u128 bucket oracle with at most sixty advances.
    ///
    /// # Errors
    /// Returns invalid bucket arithmetic or a duration, timestamp, regression or bound mismatch.
    #[test]
    fn all_duration_presets_custom_and_u64_boundaries_match_wide_integer_oracle() -> Result<(), String> {
        for seconds in [10_u16, 30, 60, 120, 300, 600, 900, 137] {
            let mut history = History::new(seconds);
            let duration = u64::from(seconds) * 1000;
            for now in [
                0,
                1,
                duration.checked_div(60).checked()?,
                duration.checked_div(60).checked()? + 1,
                duration - 1,
                duration,
                u64::MAX - duration,
                u64::MAX - 1,
                u64::MAX,
            ] {
                check!(history.advance(now) <= 60);
                history.observe(3.0, now);
                let ordinal =
                    u64::try_from((u128::from(now) * 60).checked_div(u128::from(duration)).checked()?).checked()?;
                check_eq!(history.view().newest_ordinal(), ordinal);
                let points: Vec<_> = history.view().iter().collect();
                check!(points.len() <= 60);
                for (i, (at, _)) in points.iter().copied().enumerate() {
                    let bucket = ordinal - u64::try_from(points.len() - 1 - i).checked()?;
                    check_eq!(
                        at,
                        u64::try_from((u128::from(bucket) * u128::from(duration)).div_ceil(60)).checked()?
                    );
                    check!(at <= now);
                }
            }
            check!(history.advance(0) <= 60);
            check_eq!(history.view().bounds(), None, "time regression clears the window");
            history.observe(4.0, 0);
            check_eq!(history.view().bounds(), Some((4.0, 4.0)));
            check_eq!(history.advance(86_400_000), 60);
            check_eq!(history.view().bounds(), None);
        }
        Ok(())
    }

    /// Changing graph duration clears only graph history, preserving average and raw extrema.
    ///
    /// # Panics
    /// Fails if changing graph duration modifies the mean or extrema.
    #[test]
    fn history_duration_change_does_not_reset_statistics() {
        let mut state = SensorState::new();
        assert!(state.ingest(1.0, 0, PeakMode::Maximum));
        assert!(state.ingest(3.0, 5_000, PeakMode::Maximum));
        state.set_history_duration(10);
        assert_eq!(state.history().bounds(), None);
        assert_eq!(state.get_average(), Some(2.0));
        assert_eq!((state.minimum(), state.maximum()), (Some(1.0), Some(3.0)));
    }

    /// Last-observation replacement preserves the exact floating-point bits, including negative zero.
    ///
    /// # Errors
    /// Returns a missing or bitwise different last value, including the sign of zero.
    #[test]
    fn bucket_retains_bit_exact_last_observation_including_signed_zero() -> Result<(), String> {
        let mut history = History::new(10);
        history.observe(0.0, 0);
        history.observe(-0.0, 1);
        let last = history.view().iter().last().checked()?.1.checked()?;
        check_eq!(last.to_bits(), (-0.0_f32).to_bits());
        Ok(())
    }
}
