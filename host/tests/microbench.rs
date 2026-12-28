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
//! Target benchmark admission/restoration and deterministic workload oracles, without timing hardware.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check counter timing, operation order or workload output against the recorded scenarios.
    use dashboard_host_validation::microbench::{
        self,
        Budget,
        Counter,
        Error,
        Measurement,
        SUITE_US,
        Timebase,
        TimerPort,
        TimerSource,
    };

    use super::checks::{Checked as _, check, check_eq};

    /// Returns an independent running 12MHz reference divided to 1MHz, with both debug-pause bits initially set.
    fn timer() -> Timebase {
        Timebase {
            paused: false,
            source: TimerSource::Tick,
            tick_enabled: true,
            tick_running: true,
            tick_cycles: 12,
            reference_hz: 12_000_000,
            debug_pause: 6,
        }
    }
    /// In-memory timer port with readback-failure injection for pause-bit ownership tests.
    struct Port {
        /// Current register-derived timer configuration returned by readback.
        state: Timebase,
        /// Requested debug-pause writes in order, including deliberately ignored writes.
        writes: Vec<u32>,
        /// Ignore writes of zero so clearing debug pause fails verification.
        fail_clear: bool,
        /// Ignore writes of six so restoring the initial debug-pause bits fails.
        fail_restore: bool,
    }
    impl TimerPort for Port {
        /// Returns the current synthetic timer register snapshot.
        fn read(&self) -> Timebase { self.state }

        /// Records `value` and applies it to debug-pause bits unless the matching
        /// clear/restore failure flag is set; no real timer is touched.
        fn write_debug_pause(
            &mut self,
            value: u32,
        ) {
            self.writes.push(value);
            if !(self.fail_clear && value == 0 || self.fail_restore && value == 6) {
                self.state.debug_pause = value;
            }
        }
    }
    /// Returns the normal timer fixture with no injected failures and an empty write log.
    fn port() -> Port {
        Port {
            state: timer(),
            writes: vec![],
            fail_clear: false,
            fail_restore: false,
        }
    }
    /// Returns a synthetic enabled DWT sample at wall microseconds `us` with raw
    /// wrapping `cycles`, TRCENA set and no unavailable/locked control bits.
    fn counter(
        us: u64,
        cycles: u32,
    ) -> Counter {
        Counter {
            wall_us: us,
            cycles,
            control: 1,
            demcr: 1 << 24,
        }
    }

    /// Admits one counter wrap and valid clock bounds, rejecting stalled/regressed wall time and impossible/unavailable
    /// cycles.
    ///
    /// # Errors
    /// Returns an unexpected cycle delta, accepted invalid counter or incorrect clock error.
    #[test]
    fn raw_cycle_wrap_is_valid_but_missing_or_impossible_counters_are_explicit_errors() -> Result<(), String> {
        check_eq!(
            Measurement::check(counter(10, 20), counter(20, 2020), 250_000_000)
                .checked()?
                .cycles,
            2000
        );
        check_eq!(
            Measurement::check(counter(10, u32::MAX - 99), counter(11, 100), 300_000_000)
                .checked()?
                .cycles,
            200
        );
        for (first, second, hz) in [
            (counter(1, 1), counter(1, 2), 150_000_000),
            (counter(2, 1), counter(1, 2), 150_000_000),
            (counter(0, 1), counter(SUITE_US + 1, 2), 150_000_000),
            (counter(0, 1), counter(1, 1), 150_000_000),
            (counter(0, 1), counter(1, 10000), 150_000_000),
            (counter(0, 1), counter(1, 2), 0),
            (counter(0, 1), counter(1, 2), 300_000_001),
        ] {
            check!(Measurement::check(first, second, hz).is_err());
        }
        for mask in [1 << 25_i32, 1 << 23_i32] {
            let mut first = counter(10, 1);
            first.control |= mask;
            check_eq!(
                Measurement::check(first, counter(20, 100), 150_000_000),
                Err(Error::CounterUnavailable)
            );
        }
        let mut first = counter(0, 1);
        first.control = 0;
        check_eq!(
            Measurement::check(first, counter(1, 100), 150_000_000),
            Err(Error::CounterUnavailable)
        );
        first = counter(0, 1);
        first.demcr = 0;
        check_eq!(
            Measurement::check(first, counter(1, 100), 150_000_000),
            Err(Error::CounterUnavailable)
        );
        check!(Measurement::check(counter(u64::MAX - SUITE_US, 1), counter(u64::MAX, 100), 150_000_000).is_ok());
        Ok(())
    }

    /// Success/error normal returns restore debug-pause bits; invalid initial/readback/end-state timers fail closed.
    ///
    /// # Panics
    /// Fails on an incorrect pause-bit write, restoration, workload admission or reported error.
    #[test]
    fn every_normal_exit_restores_debug_pause_and_failed_timebases_never_run() {
        for fail in [false, true] {
            let mut device = port();
            let result = microbench::with_running_timer(&mut device, |running| {
                assert_eq!(running.read().debug_pause, 0);
                if fail { Err(Error::Checksum) } else { Ok(42_i32) }
            });
            assert_eq!(device.state, timer());
            assert_eq!(device.writes, vec![0, 6]);
            assert_eq!(result, if fail { Err(Error::Checksum) } else { Ok(42_i32) });
        }
        for field in 0_i32..7_i32 {
            let mut device = port();
            match field {
                0_i32 => device.state.paused = true,
                1_i32 => device.state.source = TimerSource::System,
                2_i32 => device.state.tick_enabled = false,
                3_i32 => device.state.tick_running = false,
                4_i32 => device.state.tick_cycles = 13,
                5_i32 => device.state.reference_hz = 0,
                _ => device.state.reference_hz = 12_000_001,
            }
            let mut ran = false;
            assert_eq!(
                microbench::with_running_timer(&mut device, |_| -> Result<(), Error> {
                    ran = true;
                    Ok(())
                }),
                Err(Error::Timebase)
            );
            assert!(!ran, "invalid timer ran");
            assert_eq!(device.writes.len(), 0, "invalid timebase must not write pause bits");
        }
        let mut clear_failure = port();
        clear_failure.fail_clear = true;
        let mut ran = false;
        assert_eq!(
            microbench::with_running_timer(&mut clear_failure, |_| -> Result<(), Error> {
                ran = true;
                Ok(())
            }),
            Err(Error::Timebase)
        );
        assert!(!ran, "failed clear ran");
        assert_eq!(clear_failure.writes, vec![0, 6]);
        let mut restore_failure = port();
        restore_failure.fail_restore = true;
        assert_eq!(
            microbench::with_running_timer(&mut restore_failure, |_| Ok(42_i32)),
            Err(Error::Restore)
        );
        let mut unstable = port();
        assert_eq!(
            microbench::with_running_timer(&mut unstable, |running| {
                running.state.tick_cycles = 7;
                Ok(42_i32)
            }),
            Err(Error::Timebase)
        );
        assert_eq!(unstable.state.debug_pause, 6);
    }

    /// Operation/count/time limits, overlaps and clock reversal permanently close the current suite's admission.
    ///
    /// # Errors
    /// Returns an incorrect admission, timeout or failure to close a rejected budget.
    #[test]
    fn total_budget_operation_cap_and_regressed_clocks_close_admission() -> Result<(), String> {
        let mut budget = Budget::new(10);
        for n in 0..4 {
            budget.admit(10 + n * 10, 8).checked()?;
            budget.finish(11 + n * 10).checked()?;
        }
        check_eq!(budget.admit(100, 1), Err(Error::Budget));
        let mut elapsed = Budget::new(0);
        elapsed.admit(0, 1).checked()?;
        elapsed.finish(SUITE_US).checked()?;
        check_eq!(elapsed.admit(SUITE_US, 1), Err(Error::Budget));
        let mut regressed = Budget::new(10);
        check_eq!(regressed.admit(9, 1), Err(Error::Clock));
        check_eq!(regressed.admit(11, 1), Err(Error::Budget));
        let mut deadline = Budget::new(0);
        deadline.admit(0, 1).checked()?;
        check_eq!(deadline.finish(SUITE_US + 1), Err(Error::Budget));
        let mut overlap = Budget::new(0);
        overlap.admit(0, 1).checked()?;
        check_eq!(overlap.admit(0, 1), Err(Error::Budget));
        check_eq!(Budget::new(0).admit(0, 0), Err(Error::Budget));
        Ok(())
    }

    /// Every bounded production kernel matches an independent framebuffer/history oracle and its frozen checksum.
    ///
    /// # Errors
    /// Returns a reference draw failure, differing pixel, history observation or kernel checksum.
    #[test]
    fn target_workloads_match_reference_pixels_and_history_after_every_bounded_batch() -> Result<(), String> {
        use dashboard_host_validation::display::FrameBuffer;
        use dashboard_host_validation::microbench::workload::{Fixture, Kernel};
        let mut checksums = Vec::new();
        for kind in Kernel::ALL {
            let mut frame = Box::new(FrameBuffer::new());
            let mut fixture = Fixture::new();
            let mut reference = Reference(vec![0; 320 * 240], Ok(()));
            for _ in 0..microbench::ITERATIONS {
                fixture.run(kind, &mut frame);
            }
            match kind {
                Kernel::Clear => reference.clear(Rgb565::new(3, 17, 29)).checked()?,
                Kernel::Clipped => {
                    let palette = (0_u16..23 * 27)
                        .map(|index| {
                            Ok(Rgb565::new(
                                index.to_le_bytes()[0] & 31,
                                index.checked_div(5).checked()?.to_le_bytes()[0] & 63,
                                index.checked_div(11).checked()?.to_le_bytes()[0] & 31,
                            ))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    reference
                        .fill_contiguous(&Rectangle::new(Point::new(-3, 221), Size::new(23, 27)), palette)
                        .checked()?;
                }
                Kernel::GraphWidget => {
                    graph_reference(&mut reference)?;
                }
                Kernel::History => {
                    let snapshot = fixture.snapshot();
                    check_eq!(snapshot.value(), Some(-8.0));
                    check_eq!((snapshot.minimum(), snapshot.maximum()), (Some(-9.0), Some(9.0)));
                    let mean_window: Vec<_> = (0_u8..19)
                        .cycle()
                        .skip(512)
                        .take(60)
                        .map(|value| f32::from(value) - 9.0)
                        .collect();
                    check_eq!(snapshot.get_average(), Some(mean_window.iter().sum::<f32>() / 60.0));
                    let history = snapshot.history();
                    check_eq!((history.count(), history.bounds()), (24, Some((-9.0, 9.0))));
                    let expected: Vec<_> = (0_u8..19)
                        .cycle()
                        .skip(548)
                        .take(24)
                        .map(|value| f32::from(value) - 9.0)
                        .collect();
                    check_eq!(
                        history.iter().filter_map(|(_, value)| value).collect::<Vec<_>>(),
                        expected
                    );
                }
            }
            reference.1?;
            for (pixel, expected) in frame.as_chunks::<2>().0.iter().zip(reference.0) {
                check_eq!(u16::from_be_bytes([pixel[0], pixel[1]]), expected);
            }
            let checksum = fixture.checksum(kind, &frame).checked()?;
            checksums.push(checksum);
        }
        check_eq!(checksums, Kernel::ALL.map(Kernel::expected_checksum));
        Ok(())
    }
    use core::convert::Infallible;

    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    /// Independent pixel-wise landscape target; avoids production packed-fill implementations.
    struct Reference(
        /// Row-major packed RGB565 values, exactly 320x240 entries.
        Vec<u16>,
        /// First invalid in-panel write from the infallible drawing API.
        Result<(), String>,
    );
    impl Reference {
        /// Record the in-panel `point` in row-major order with `colour`.
        ///
        /// # Errors
        /// Returns an unrepresentable coordinate or insufficient storage.
        fn plot(
            &mut self,
            point: Point,
            colour: Rgb565,
        ) -> Result<(), String> {
            let index = usize::try_from(point.y)
                .checked()?
                .checked_mul(320)
                .checked()?
                .checked_add(usize::try_from(point.x).checked()?)
                .checked()?;
            *self.0.get_mut(index).checked()? = colour.into_storage();
            Ok(())
        }
    }
    impl OriginDimensions for Reference {
        /// Returns the landscape dimensions used by the fixed target kernels.
        fn size(&self) -> Size { Size::new(320, 240) }
    }
    impl DrawTarget for Reference {
        /// Native panel colour encoding.
        type Color = Rgb565;
        /// Kernel drawing requires an infallible target. The test checks the first stored fault.
        type Error = Infallible;

        /// Writes panel `pixels` to the reference raster, ignoring off-screen points.
        ///
        /// Returns success while retaining the first failed in-panel coordinate for the test.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Rgb565>>,
        {
            for Pixel(point, colour) in pixels {
                if self.1.is_ok() && (0_i32..320_i32).contains(&point.x) && (0_i32..240_i32).contains(&point.y) {
                    self.1 = self.plot(point, colour);
                }
            }
            Ok(())
        }
    }

    /// Paint the wrapped history and boost widget into `reference` using the independent pixel target.
    ///
    /// # Errors
    /// Returns a missing or incorrectly colored newest graph endpoint.
    fn graph_reference(reference: &mut Reference) -> Result<(), String> {
        use dashboard_host_validation::widgets::primitives::{GraphRing, draw_mini_graph};
        use dashboard_host_validation::widgets::{BoostDisplay, CellBounds, draw_boost_cell};
        let mut graph = [0.0; 60];
        for (point, value) in graph.iter_mut().zip((0_u8..11).cycle()) {
            *point = f32::from(value) * 0.25;
        }
        graph[16] = 8.0;
        draw_mini_graph(
            reference,
            Rectangle::new(Point::new(160, 184), Size::new(155, 55)),
            GraphRing {
                buffer: &graph,
                capacity: 60,
                start: 17,
                count: 60,
            },
            (0.0, 8.0),
            |_| Rgb565::WHITE,
        );
        draw_boost_cell(
            reference,
            CellBounds {
                left: 0,
                top: 0,
                width: 160,
                height: 110,
            },
            1.6,
            2.7,
            BoostDisplay {
                show_psi: true,
                show_easter_egg: false,
                blink_on: true,
                shake_offset: 0,
            },
        );
        check_eq!(
            *reference.0.get(186 * 320 + 312).checked()?,
            Rgb565::WHITE.into_storage()
        );

        Ok(())
    }
}
