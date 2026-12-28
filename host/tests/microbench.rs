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
#[test]
fn raw_cycle_wrap_is_valid_but_missing_or_impossible_counters_are_explicit_errors() {
    assert_eq!(
        Measurement::check(counter(10, 20), counter(20, 2020), 250_000_000)
            .unwrap()
            .cycles,
        2000
    );
    assert_eq!(
        Measurement::check(counter(10, u32::MAX - 99), counter(11, 100), 300_000_000)
            .unwrap()
            .cycles,
        200
    );
    for (a, b, hz) in [
        (counter(1, 1), counter(1, 2), 150_000_000),
        (counter(2, 1), counter(1, 2), 150_000_000),
        (counter(0, 1), counter(SUITE_US + 1, 2), 150_000_000),
        (counter(0, 1), counter(1, 1), 150_000_000),
        (counter(0, 1), counter(1, 10000), 150_000_000),
        (counter(0, 1), counter(1, 2), 0),
        (counter(0, 1), counter(1, 2), 300_000_001),
    ] {
        assert!(Measurement::check(a, b, hz).is_err());
    }
    for mask in [1 << 25, 1 << 23] {
        let mut a = counter(10, 1);
        a.control |= mask;
        assert_eq!(
            Measurement::check(a, counter(20, 100), 150_000_000),
            Err(Error::CounterUnavailable)
        );
    }
    let mut a = counter(0, 1);
    a.control = 0;
    assert_eq!(
        Measurement::check(a, counter(1, 100), 150_000_000),
        Err(Error::CounterUnavailable)
    );
    a = counter(0, 1);
    a.demcr = 0;
    assert_eq!(
        Measurement::check(a, counter(1, 100), 150_000_000),
        Err(Error::CounterUnavailable)
    );
    assert!(Measurement::check(counter(u64::MAX - SUITE_US, 1), counter(u64::MAX, 100), 150_000_000).is_ok());
}

/// Success/error normal returns restore debug-pause bits; invalid initial/readback/end-state timers fail closed.
#[test]
fn every_normal_exit_restores_debug_pause_and_failed_timebases_never_run() {
    for fail in [false, true] {
        let mut p = port();
        let r = microbench::with_running_timer(&mut p, |p| {
            assert_eq!(p.read().debug_pause, 0);
            if fail { Err(Error::Checksum) } else { Ok(42) }
        });
        assert_eq!(p.state, timer());
        assert_eq!(p.writes, vec![0, 6]);
        assert_eq!(r, if fail { Err(Error::Checksum) } else { Ok(42) });
    }
    for field in 0..7 {
        let mut p = port();
        match field {
            0 => p.state.paused = true,
            1 => p.state.source = TimerSource::System,
            2 => p.state.tick_enabled = false,
            3 => p.state.tick_running = false,
            4 => p.state.tick_cycles = 13,
            5 => p.state.reference_hz = 0,
            _ => p.state.reference_hz = 12_000_001,
        }
        assert_eq!(
            microbench::with_running_timer(&mut p, |_| -> Result<(), Error> { panic!("invalid timer ran") }),
            Err(Error::Timebase)
        );
        assert!(p.writes.is_empty());
    }
    let mut p = port();
    p.fail_clear = true;
    assert_eq!(
        microbench::with_running_timer(&mut p, |_| -> Result<(), Error> { panic!("failed clear ran") }),
        Err(Error::Timebase)
    );
    assert_eq!(p.writes, vec![0, 6]);
    let mut p = port();
    p.fail_restore = true;
    assert_eq!(microbench::with_running_timer(&mut p, |_| Ok(42)), Err(Error::Restore));
    let mut p = port();
    assert_eq!(
        microbench::with_running_timer(&mut p, |p| {
            p.state.tick_cycles = 7;
            Ok(42)
        }),
        Err(Error::Timebase)
    );
    assert_eq!(p.state.debug_pause, 6);
}

/// Operation/count/time limits, overlaps and clock reversal permanently close the current suite's admission.
#[test]
fn total_budget_operation_cap_and_regressed_clocks_close_admission() {
    let mut b = Budget::new(10);
    for n in 0..4 {
        b.admit(10 + n * 10, 8).unwrap();
        b.finish(11 + n * 10).unwrap();
    }
    assert_eq!(b.admit(100, 1), Err(Error::Budget));
    let mut b = Budget::new(0);
    b.admit(0, 1).unwrap();
    b.finish(SUITE_US).unwrap();
    assert_eq!(b.admit(SUITE_US, 1), Err(Error::Budget));
    let mut b = Budget::new(10);
    assert_eq!(b.admit(9, 1), Err(Error::Clock));
    assert_eq!(b.admit(11, 1), Err(Error::Budget));
    let mut b = Budget::new(0);
    b.admit(0, 1).unwrap();
    assert_eq!(b.finish(SUITE_US + 1), Err(Error::Budget));
    let mut b = Budget::new(0);
    b.admit(0, 1).unwrap();
    assert_eq!(b.admit(0, 1), Err(Error::Budget));
    assert_eq!(Budget::new(0).admit(0, 0), Err(Error::Budget));
}

/// Every bounded production kernel matches an independent framebuffer/history oracle and its frozen checksum.
#[test]
fn target_workloads_match_reference_pixels_and_history_after_every_bounded_batch() {
    use dashboard_host_validation::display::FrameBuffer;
    use dashboard_host_validation::microbench::workload::{Fixture, Kernel};
    use dashboard_host_validation::widgets::primitives::{GraphRing, draw_mini_graph};
    use dashboard_host_validation::widgets::{BoostDisplay, CellBounds, draw_boost_cell};
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    /// Independent pixel-wise landscape target; avoids production packed-fill implementations.
    struct Reference(
        /// Row-major packed RGB565 values, exactly 320x240 entries.
        Vec<u16>,
    );
    impl OriginDimensions for Reference {
        /// Returns the landscape dimensions used by the fixed target kernels.
        fn size(&self) -> Size { Size::new(320, 240) }
    }
    impl DrawTarget for Reference {
        /// Native panel colour encoding.
        type Color = Rgb565;
        /// Coordinate clipping and fixed storage have no recoverable draw failure.
        type Error = core::convert::Infallible;

        /// Writes in-panel `pixels` and ignores others. Returns `Ok(())`;
        /// construction must provide the full 76800-entry backing vector.
        fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error> {
            for Pixel(p, c) in pixels {
                if (0..320).contains(&p.x) && (0..240).contains(&p.y) {
                    self.0[p.y as usize * 320 + p.x as usize] = c.into_storage();
                }
            }
            Ok(())
        }
    }
    let mut checksums = Vec::new();
    for kind in Kernel::ALL {
        let mut frame = Box::new(FrameBuffer::new());
        let mut f = Fixture::new();
        let mut reference = Reference(vec![0; 320 * 240]);
        for _ in 0..microbench::ITERATIONS {
            f.run(kind, &mut frame);
        }
        match kind {
            Kernel::Clear => reference.clear(Rgb565::new(3, 17, 29)).unwrap(),
            Kernel::Clipped => {
                reference
                    .fill_contiguous(
                        &Rectangle::new(Point::new(-3, 221), Size::new(23, 27)),
                        (0..23 * 27).map(|i| Rgb565::new((i % 32) as u8, ((i / 5) % 64) as u8, ((i / 11) % 32) as u8)),
                    )
                    .unwrap()
            }
            Kernel::GraphWidget => {
                let mut graph = core::array::from_fn::<_, 60, _>(|i| (i % 11) as f32 * 0.25);
                graph[16] = 8.0;
                draw_mini_graph(
                    &mut reference,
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
                    &mut reference,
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
                assert_eq!(reference.0[186 * 320 + 312], Rgb565::WHITE.into_storage());
            }
            Kernel::History => {
                let s = f.snapshot();
                assert_eq!(s.value(), Some(-8.0));
                assert_eq!((s.minimum(), s.maximum()), (Some(-9.0), Some(9.0)));
                let expected: Vec<f32> = (512..572).map(|i| (i % 19) as f32 - 9.0).collect();
                assert_eq!(s.get_average(), Some(expected.iter().sum::<f32>() / 60.0));
                let history = s.history();
                assert_eq!((history.count(), history.bounds()), (24, Some((-9.0, 9.0))));
                let expected: Vec<_> = (548..572).map(|i| (i % 19) as f32 - 9.0).collect();
                assert_eq!(history.iter().filter_map(|(_, v)| v).collect::<Vec<_>>(), expected);
            }
        }
        for (pixel, expected) in frame.as_chunks::<2>().0.iter().zip(reference.0) {
            assert_eq!(u16::from_be_bytes([pixel[0], pixel[1]]), expected);
        }
        let checksum = f.checksum(kind, &frame).unwrap();
        checksums.push(checksum);
    }
    assert_eq!(checksums, Kernel::ALL.map(Kernel::expected_checksum));
}
