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
//! Completed-frame trace identity, interval arithmetic, compact storage and elapsed-time completion rates.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Round-trip the bounded trace and check completion-based rate windows.
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::display::telemetry::{
        CompletionRate,
        FrameTrace,
        RenderTrace,
        TelemetryError,
        TraceRing,
    };
    use dashboard_host_validation::input_trace::InputTrace;

    use super::checks::{Checked as _, check, check_eq};

    /// Guards compact trace size and the 64-entry RAM budget on the wider native host ABI.
    ///
    /// # Panics
    /// Fails if the compact ring exceeds the RAM allocation for 64 records.
    #[test]
    fn trace_storage_retains_the_64_entry_ram_budget() {
        assert_eq!(size_of::<FrameTrace>(), 152);
        assert_eq!(size_of::<Option<FrameTrace>>(), 152);
        // Native usize is wider than ARM's; neither target needs more than this.
        assert!(size_of::<TraceRing<64>>() <= 9752);
    }

    /// Optional sample/input/cycle fields round-trip at zero and maximum values without reserving a cycle sentinel.
    ///
    /// # Errors
    /// Returns an error on a lost optional trace value or confusion between zero and missing data.
    #[test]
    fn trace_roundtrips_all_optional_fields_without_reserving_any_cycle_value() -> Result<(), String> {
        for at in [0, 37, u64::MAX] {
            for active_cycles in [None, Some(0), Some(1), Some(u64::MAX)] {
                for sample_us in [None, Some(0), Some(at)] {
                    for input in [
                        None,
                        Some(InputTrace {
                            first_id: u64::MAX,
                            last_id: u64::MAX,
                            observed_us: 0,
                            accepted_us: at,
                            consumed_us: at,
                            events: u32::MAX,
                        }),
                    ] {
                        let render = RenderTrace {
                            active_cycles,
                            sample_us,
                            input,
                            ..RenderTrace::instant(at)
                        };
                        let token = FrameToken {
                            buffer: BufferId::Second,
                            sequence: u64::MAX,
                        };
                        let trace = FrameTrace::finish(token, render, at, at, 153_600).checked()?;
                        check_eq!(trace.render(), render);
                        check_eq!(trace.token(), token);
                        check_eq!(
                            (trace.started_us(), trace.completed_us(), trace.payload_bytes()),
                            (at, at, 153_600)
                        );
                        check_eq!(trace.sample_age_us(), sample_us.map(|sample| at - sample));
                        check_eq!(trace.input_age_us(), input.map(|_| at));
                        check_eq!(trace.input_after_consume_us(), input.map(|_| 0));
                        check_eq!(
                            (
                                trace.render_us(),
                                trace.queue_us(),
                                trace.transfer_observed_us(),
                                trace.total_us()
                            ),
                            (0, 0, 0, 0)
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// The full ring preserves missing/zero/max cycle states and chronological newest entries through overwrite.
    ///
    /// # Errors
    /// Returns an error on an overwritten trace read out of order or with invented measurements.
    #[test]
    fn full_trace_ring_preserves_missing_zero_and_max_cycles_through_overwrites() -> Result<(), String> {
        let make = |sequence, at| {
            FrameTrace::finish(
                FrameToken {
                    buffer: BufferId::First,
                    sequence,
                },
                RenderTrace {
                    active_cycles: match sequence.strict_rem(3) {
                        0 => None,
                        1 => Some(0),
                        _ => Some(u64::MAX),
                    },
                    sample_us: Some(0),
                    ..RenderTrace::instant(at)
                },
                at,
                at,
                2,
            )
            .checked()
        };
        let mut ring = TraceRing::<64>::new();
        for sequence in 1..=130 {
            check!(ring.push(make(sequence, sequence * 10)?));
        }
        check_eq!((ring.len(), ring.overwritten()), (64, 66));
        for index in 0..64 {
            let sequence = u64::try_from(index).checked()?.strict_add(67);
            check_eq!(ring.get(index), Some(make(sequence, sequence * 10)?));
        }
        check_eq!(ring.latest(), Some(make(130, 1300)?));
        check!(!ring.push(make(130, 1300)?));
        check!(!ring.push(make(131, 0)?));
        check_eq!((ring.len(), ring.overwritten()), (64, 66));
        check!(ring.get(64).is_none());
        Ok(())
    }

    /// Only valid tokens, whole pixels and feasible, chronological input batches are admitted.
    ///
    /// # Errors
    /// Returns an error on acceptance of an invalid token or inconsistent timestamp pair.
    #[test]
    fn compact_trace_still_rejects_invalid_tokens_payloads_and_input_metadata() -> Result<(), String> {
        let good = frame(1)?;
        let mut token = good.token();
        token.sequence = 0;
        for (identity, bytes) in [(token, 2), (good.token(), 3)] {
            check_eq!(
                FrameTrace::finish(identity, good.render(), 180, 220, bytes).map(|_| ()),
                Err(TelemetryError::Metadata),
                "rejected frame identity or pixel width"
            );
        }
        let input = InputTrace {
            first_id: 1,
            last_id: 2,
            observed_us: 1,
            accepted_us: 2,
            consumed_us: 3,
            events: 2,
        };
        let finish = |batch| {
            let mut render = good.render();
            render.input = Some(batch);
            FrameTrace::finish(good.token(), render, 180, 220, 2)
        };
        check_eq!(
            finish(input).map(|item| item.render().input),
            Ok(Some(input)),
            "valid matched count"
        );
        for invalid in [
            InputTrace { events: 1, ..input },
            InputTrace { first_id: 0, ..input },
            InputTrace { first_id: 3, ..input },
            InputTrace {
                observed_us: 3,
                ..input
            },
            InputTrace {
                accepted_us: 4,
                ..input
            },
            InputTrace {
                consumed_us: 101,
                ..input
            },
            InputTrace { events: 0, ..input },
        ] {
            check_eq!(finish(invalid).map(|_| ()), Err(TelemetryError::Clock), "{invalid:?}");
        }
        Ok(())
    }

    /// Returns buffer A's full-payload trace with nonzero `sequence`, render 100..140us,
    /// queue 170us and observed transfer 180..220us.
    ///
    /// # Errors
    /// Reports an invalid sequence number or timing interval.
    fn frame(sequence: u64) -> Result<FrameTrace, String> {
        FrameTrace::finish(
            FrameToken {
                buffer: BufferId::First,
                sequence,
            },
            RenderTrace {
                start_us: 100,
                end_us: 140,
                queued_us: 170,
                blocked_us: 25,
                sample_us: Some(90),
                active_cycles: Some(200),
                input: None,
            },
            180,
            220,
            153_600,
        )
        .checked()
    }

    /// Render, queue, observed transfer, total and sample-age intervals retain their distinct endpoints and units.
    ///
    /// # Errors
    /// Returns an error on cross-frame trace mixing or an incorrect stage duration.
    #[test]
    fn trace_joins_one_frame_and_distinguishes_each_interval() -> Result<(), String> {
        let trace = frame(1)?;
        check_eq!(trace.render_us(), 40);
        check_eq!(trace.queue_us(), 10);
        check_eq!(trace.transfer_observed_us(), 40);
        check_eq!(trace.total_us(), 120);
        check_eq!(trace.sample_age_us(), Some(130));
        check_eq!(trace.render().blocked_us, 25);
        check_eq!(trace.payload_bytes(), 153_600);
        Ok(())
    }

    /// Inverted times, excessive blocked work and invalid payload lengths fail; instantaneous u64-max traces remain
    /// valid.
    ///
    /// # Errors
    /// Returns an error on a malformed interval converted into a valid zero or wrapped duration.
    #[test]
    fn malformed_trace_cannot_underflow_or_claim_zero_byte_frames() -> Result<(), String> {
        let good = frame(1)?;
        for render in [
            RenderTrace {
                end_us: 99,
                ..good.render()
            },
            RenderTrace {
                queued_us: 139,
                ..good.render()
            },
            RenderTrace {
                blocked_us: 31,
                ..good.render()
            },
            RenderTrace {
                sample_us: Some(101),
                ..good.render()
            },
        ] {
            check!(FrameTrace::finish(good.token(), render, 180, 220, 153_600).is_err());
        }
        for (start, end, bytes) in [(169, 220, 10), (180, 179, 10), (180, 220, 0), (180, 220, 153_602)] {
            check!(FrameTrace::finish(good.token(), good.render(), start, end, bytes).is_err());
        }
        let instant = RenderTrace::instant(u64::MAX);
        let trace = FrameTrace::finish(good.token(), instant, u64::MAX, u64::MAX, 2).checked()?;
        check_eq!(trace.total_us(), 0);
        check_eq!(trace.sample_age_us(), None);
        Ok(())
    }

    /// A small ring retains the newest ordered sequences and rejects duplicate/older pushes without counting overwrite.
    ///
    /// # Errors
    /// Returns an error on a ring overwrite count or retained sequence outside the expected range.
    #[test]
    fn bounded_trace_ring_retains_order_and_reports_overwrite() -> Result<(), String> {
        let mut ring = TraceRing::<3>::new();
        check!(ring.latest().is_none());
        for seq in 1..=6 {
            check!(ring.push(frame(seq)?));
        }
        check_eq!(ring.len(), 3);
        check_eq!(ring.overwritten(), 3);
        check_eq!(ring.get(0).checked()?.token().sequence, 4);
        check_eq!(ring.get(1).checked()?.token().sequence, 5);
        check_eq!(ring.latest().checked()?.token().sequence, 6);
        check!(ring.get(3).is_none());
        check!(!ring.push(frame(6)?));
        check!(!ring.push(frame(1)?));
        check_eq!(ring.overwritten(), 3);
        Ok(())
    }

    /// Completion FPS waits for a full second, averages by total elapsed time and reports zero when no transfer
    /// completes.
    ///
    /// # Errors
    /// Returns an error on a completion rate that ignores elapsed time or misweights intervals.
    #[test]
    fn completed_fps_uses_elapsed_time_and_weighted_average() -> Result<(), String> {
        let mut meter = CompletionRate::new(0, 0);
        check!(meter.sample(999_999, 10).checked()?.is_none());
        let early = meter.sample(1_000_000, 20).checked()?.checked()?;
        check_eq!(early.current.to_bits(), 20.0_f32.to_bits());
        check_eq!(early.average.to_bits(), 20.0_f32.to_bits());
        let late = meter.sample(3_000_000, 80).checked()?.checked()?;
        check_eq!(late.current.to_bits(), 30.0_f32.to_bits());
        check!((late.average - 80.0 / 3.0).abs() < 0.00001);
        // No completion means zero current rate, even if rendering still ran.
        check_eq!(
            meter.sample(4_000_000, 80).checked()?.checked()?.current.to_bits(),
            0.0_f32.to_bits()
        );
        Ok(())
    }

    /// Accepted counter wrap contributes completions while clock/count regressions reject without corrupting the retry
    /// interval.
    ///
    /// # Errors
    /// Returns an error on incorrect counter wrap handling or acceptance of invalid completion timing.
    #[test]
    fn completed_fps_handles_counter_wrap_and_rejects_clock_or_count_regressions() -> Result<(), String> {
        let mut meter = CompletionRate::new(10, u32::MAX - 5);
        check!(meter.sample(9, u32::MAX).is_err());
        check_eq!(
            meter.sample(1_000_010, 4).checked()?.checked()?.current.to_bits(),
            10.0_f32.to_bits()
        );
        check!(meter.sample(2_000_010, 3).is_err());
        check_eq!(
            meter.sample(2_000_010, 14).checked()?.checked()?.current.to_bits(),
            10.0_f32.to_bits()
        );
        let mut saturated_clock = CompletionRate::new(u64::MAX, 0);
        check!(saturated_clock.sample(u64::MAX, 0).checked()?.is_none());
        Ok(())
    }
}
