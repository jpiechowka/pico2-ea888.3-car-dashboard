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
//! Bounded timing-window admission, independent quantile checks and telemetry capacity.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Compare elapsed work intervals with retained frame and input evidence.
    use core::array;
    use std::io::{Write as _, stdout};

    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
    use dashboard_host_validation::display::window::{FrameWindow, WINDOW_US};
    use dashboard_host_validation::input_trace::{InputCounters, InputTrace};
    use dashboard_host_validation::telemetry_protocol;

    use super::checks::{Checked as _, check, check_eq};

    /// Missing cycle data taints only its current window; transfer distributions and later zero survive.
    ///
    /// # Errors
    /// Returns an error on loss of transfer timing when cycle evidence is unavailable.
    #[test]
    fn unavailable_cycle_observation_preserves_transfer_distributions_and_expires_with_window() -> Result<(), String> {
        let mut window = FrameWindow::new(0);
        let original = trace(1, 10, 20, 30, 40)?;
        let missing = FrameTrace::finish(
            original.token(),
            RenderTrace {
                active_cycles: None,
                ..original.render()
            },
            original.started_us(),
            original.completed_us(),
            original.payload_bytes(),
        )
        .checked()?;
        window.record(missing).checked()?;
        window.record(trace(2, 50, 60, 70, 80)?).checked()?;
        let report = window.report(WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(report.frames, 2);
        check_eq!(report.active_cycles, None);
        check_eq!(report.metrics[3].samples, 2);
        check_eq!(report.metrics[3].max, Some(10));
        let mut rows = Vec::new();
        telemetry_protocol::frames(report, |row| rows.push(row.to_owned())).checked()?;
        check_eq!(rows.first().checked()?.as_str(), "FRAME2,1,0,30000000,2,307200,na,0");
        check_eq!(
            window
                .report(2 * WINDOW_US, InputCounters::ZERO)
                .checked()?
                .checked()?
                .active_cycles,
            Some(0)
        );
        Ok(())
    }

    /// Returns a full-frame trace with sequence `id`, render `start`/`end`, transfer `tx` and `done`.
    ///
    /// All times are microseconds; queueing ends two microseconds after `end`, with ten active cycles.
    /// Invalid ordering and overflowing queue times fail before a trace is admitted.
    ///
    /// # Errors
    /// Reports overflow or a rejected render or transfer timeline.
    fn trace(
        id: u64,
        start: u64,
        end: u64,
        tx: u64,
        done: u64,
    ) -> Result<FrameTrace, String> {
        FrameTrace::finish(
            FrameToken {
                buffer: BufferId::First,
                sequence: id,
            },
            RenderTrace {
                start_us: start,
                end_us: end,
                queued_us: end.checked_add(2).checked()?,
                blocked_us: 2,
                active_cycles: Some(10),
                sample_us: Some(0),
                input: None,
            },
            tx,
            done,
            153_600,
        )
        .checked()
    }

    /// Thirty-second reports reject backdated frames and retain inter-completion intervals across idle windows.
    ///
    /// # Errors
    /// Returns an error on a missing or double-counted sample at a window boundary.
    #[test]
    fn thirty_second_windows_preserve_boundary_intervals_and_report_idle() -> Result<(), String> {
        let mut window = FrameWindow::new(0);
        check!(window.report(WINDOW_US - 1, InputCounters::ZERO).checked()?.is_none());
        // A frame cannot arrive behind the reporting clock.
        check!(window.record(trace(1, 10, 20, 30, 40)?).is_err());
        let empty = window.report(WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!((empty.sequence, empty.frames, empty.rejected), (1, 0, 1));
        check!(
            empty
                .metrics
                .iter()
                .all(|metric| metric.samples == 0 && metric.p99.is_none())
        );
        window
            .record(trace(2, WINDOW_US, WINDOW_US + 5, WINDOW_US + 10, WINDOW_US + 100)?)
            .checked()?;
        let one = window.report(2 * WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(
            (one.frames, one.payload_bytes, one.active_cycles),
            (1, 153_600, Some(10))
        );
        check_eq!(one.metrics[0].samples, 0);
        check_eq!(one.metrics[8].samples, 0);
        let idle = window.report(3 * WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(idle.frames, 0);
        window
            .record(trace(
                3,
                3 * WINDOW_US,
                3 * WINDOW_US + 5,
                3 * WINDOW_US + 10,
                3 * WINDOW_US + 100,
            )?)
            .checked()?;
        let next = window.report(4 * WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(next.metrics[0].max, Some(2 * WINDOW_US));
        check_eq!(next.metrics[8].max, Some(0));
        Ok(())
    }

    /// Alternating overlapping/serial renders match sorted latency samples and bounded histogram quantiles.
    ///
    /// # Errors
    /// Returns an error on a render contribution inconsistent with the overlap interval.
    #[test]
    fn overlapping_and_serial_render_intervals_match_an_independent_sorted_reference() -> Result<(), String> {
        let mut window = FrameWindow::new(0);
        let mut expected: [Vec<u64>; 9] = array::from_fn(|_| Vec::new());
        let mut previous = None;
        let mut bytes = 0;
        for id in 1..=1500_u64 {
            let tx = id * 10000;
            let render_start = tx - if id.is_multiple_of(2) { 9900 } else { 1000 };
            let sample = trace(id, render_start, tx - 10, tx, tx + 5000)?;
            if let Some((old_tx, old_done)) = previous {
                expected[0].push(tx + 5000 - old_done);
                expected[8].push((tx - 10).min(old_done).saturating_sub(render_start.max(old_tx)));
            }
            expected[1].push(tx - 10 - render_start);
            expected[2].push(8);
            expected[3].push(5000);
            expected[4].push(2);
            expected[5].push(tx + 5000);
            bytes += u64::from(sample.payload_bytes());
            previous = Some((tx, tx + 5000));
            window.record(sample).checked()?;
        }
        let report = window.report(WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(
            (report.frames, report.payload_bytes, report.active_cycles),
            (1500, bytes, Some(15000))
        );
        for (actual, mut values) in report.metrics.into_iter().zip(expected) {
            values.sort_unstable();
            check_eq!(usize::try_from(actual.samples).checked()?, values.len());
            check_eq!(actual.min, values.first().copied());
            check_eq!(actual.max, values.last().copied());
            for (percentile, bounds) in [(50, actual.p50), (95, actual.p95), (99, actual.p99)] {
                if values.is_empty() {
                    check_eq!(bounds, None);
                    continue;
                }
                let exact = *values
                    .get(
                        values
                            .len()
                            .checked_mul(percentile)
                            .checked()?
                            .div_ceil(100)
                            .checked_sub(1)
                            .checked()?,
                    )
                    .checked()?;
                let interval = bounds.checked()?;
                check!(interval.lower <= exact && exact <= interval.upper);
            }
        }
        Ok(())
    }

    /// Replayed frame/input identities and reversed clocks reject atomically across reporting boundaries.
    ///
    /// # Errors
    /// Returns an error on partial state changes after a rejected frame or replayed input.
    #[test]
    fn invalid_frame_or_replayed_input_is_rejected_atomically_across_reports() -> Result<(), String> {
        let mut window = FrameWindow::new(0);
        let with_input = |id, at, input_id| {
            FrameTrace::finish(
                FrameToken {
                    buffer: BufferId::Second,
                    sequence: id,
                },
                RenderTrace {
                    input: Some(InputTrace {
                        first_id: input_id,
                        last_id: input_id,
                        observed_us: 1,
                        accepted_us: 2,
                        consumed_us: 3,
                        events: 5,
                    }),
                    ..RenderTrace::instant(at)
                },
                at,
                at + 10,
                2,
            )
            .checked()
        };
        window.record(with_input(1, 10, 1)?).checked()?;
        check!(window.record(with_input(1, 30, 2)?).is_err());
        check!(window.record(with_input(2, 15, 2)?).is_err());
        check!(window.record(with_input(2, 30, 1)?).is_err());
        let first = window.report(WINDOW_US, InputCounters::ZERO).checked()?.checked()?;
        check_eq!((first.frames, first.payload_bytes, first.rejected), (1, 2, 3));
        check_eq!(
            first.metrics[6].samples,
            1,
            "five events represent only one latency batch"
        );
        check_eq!(first.metrics[6].max, Some(19));
        check_eq!(first.metrics[7].max, Some(17));
        check!(window.record(with_input(2, WINDOW_US, 1)?).is_err());
        check!(window.report(WINDOW_US - 1, InputCounters::ZERO).is_err());
        window.record(with_input(3, WINDOW_US, 3)?).checked()?;
        let counters = InputCounters {
            obscured_events: 12,
            ..InputCounters::ZERO
        };
        let second = window.report(2 * WINDOW_US, counters).checked()?.checked()?;
        check_eq!(
            (second.frames, second.rejected, second.inputs.obscured_events),
            (1, 2, 12)
        );
        Ok(())
    }

    /// Maximum clock and zero-duration frames remain defined within the 29,000-byte window-storage bound.
    ///
    /// # Errors
    /// Returns an error on overflow or an invalid rate at zero elapsed time.
    #[test]
    fn maximum_clock_and_zero_duration_have_defined_results() -> Result<(), String> {
        let mut window = FrameWindow::new(u64::MAX - WINDOW_US);
        let at = u64::MAX - WINDOW_US;
        let sample = FrameTrace::finish(
            FrameToken {
                buffer: BufferId::First,
                sequence: 1,
            },
            RenderTrace::instant(at),
            at,
            at,
            2,
        )
        .checked()?;
        window.record(sample).checked()?;
        let report = window.report(u64::MAX, InputCounters::ZERO).checked()?.checked()?;
        check_eq!(report.metrics[3].max, Some(0));
        check!(window.report(u64::MAX, InputCounters::ZERO).checked()?.is_none());
        // Leave room for radio resources while retaining every frame metric.
        let bytes = size_of::<FrameWindow>();
        writeln!(stdout().lock(), "FrameWindow static bytes: {bytes}").checked()?;
        check!(bytes <= 29000);
        Ok(())
    }

    /// Dropping pending or unpolled receives preserves queued ownership until a successful receive poll.
    ///
    /// # Errors
    /// Returns an error on a frame consumed or returned by a cancelled idle receive.
    #[test]
    fn dropping_an_idle_receive_never_consumes_or_releases_a_queued_frame() -> Result<(), String> {
        use core::future::Future as _;
        use core::task::{Context, Poll, Waker};
        use std::pin::pin;

        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        let channel = Channel::<CriticalSectionRawMutex, Box<u32>, 1>::new();
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut receiving = pin!(channel.receive());
            check!(matches!(receiving.as_mut().poll(&mut cx), Poll::Pending));
        }
        channel.try_send(Box::new(42)).checked()?;
        // Even dropping an unpolled receive while data is ready cannot take it.
        drop(channel.receive());
        let mut receiving = pin!(channel.receive());
        check_eq!(receiving.as_mut().poll(&mut cx), Poll::Ready(Box::new(42)));
        check!(channel.try_receive().is_err());
        Ok(())
    }

    /// Maximum-width values encode all twelve telemetry lines within each fixed 320-byte buffer.
    ///
    /// # Errors
    /// Returns an error on a maximum-width record exceeding the fixed encoder capacity.
    #[test]
    fn fixed_encoder_capacity_covers_all_maximum_width_fields() -> Result<(), String> {
        use dashboard_host_validation::display::window::WindowReport;
        use dashboard_host_validation::metrics::{Bounds, Distribution};
        let interval = Some(Bounds {
            lower: u64::MAX,
            upper: u64::MAX,
        });
        let distribution = Distribution {
            samples: u32::MAX,
            overflow: u32::MAX,
            rejected: u32::MAX,
            min: Some(u64::MAX),
            max: Some(u64::MAX),
            p50: interval,
            p95: interval,
            p99: interval,
        };
        let report = WindowReport {
            sequence: u64::MAX,
            start_us: u64::MAX,
            end_us: u64::MAX,
            frames: u32::MAX,
            payload_bytes: u64::MAX,
            active_cycles: Some(u64::MAX),
            rejected: u64::MAX,
            metrics: [distribution; 9],
            inputs: InputCounters {
                ignored_events: u64::MAX,
                no_damage_events: u64::MAX,
                obscured_events: u64::MAX,
                invalid: u64::MAX,
                maintenance_gaps: u64::MAX,
                encoder_dropped: u64::MAX,
                encoder_discarded: u64::MAX,
            },
        };
        let mut lines = 0_usize;
        let mut longest = 0_usize;
        telemetry_protocol::frames(report, |line| {
            longest = longest.max(line.len());
            lines = lines.strict_add(1);
        })
        .checked()?;
        check!(longest <= 320, "line too long: {longest}");
        check_eq!(lines, 12);
        Ok(())
    }
}
