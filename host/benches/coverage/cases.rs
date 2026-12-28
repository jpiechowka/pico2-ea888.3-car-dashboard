//! Fixed inputs and acceptance checks shared by benchmarks and host tests.
use std::io::Write;

use dashboard_host_validation::primitives::{GraphRing, draw_mini_graph};
use embedded_graphics::geometry::{Point, Size};
use embedded_graphics::primitives::Rectangle;

use crate::registration::Series;

/// Deterministic terminal and replay workloads for diagnostic acquisition.
pub mod diagnostics;
/// Fill primitives verified against an independent coordinate oracle.
pub mod fills;
/// Retained scenes and panel damage compared to complete pixels.
pub mod scenes;

/// Registers all verified fill/scene/diagnostic/history workloads with Criterion `suite`; write counts to `report`.
///
/// # Panics
/// Failed reference checks or a rejected report write invalidate the fixture.
pub(super) fn benchmarks<Output>(
    suite: &mut Series<'_, criterion::Criterion>,
    report: &mut Output,
) where
    Output: Write,
{
    fills::benchmarks(suite, report);
    scenes::benchmarks(suite, report);
    diagnostics::benchmarks(suite);
    history(suite);
}

/// Registers constant-history rendering and unchanged-tick workloads with `suite` after exact-output verification.
///
/// # Panics
/// A rejected constant sample or a changed no-sample snapshot fails setup.
fn history(suite: &mut Series<'_, criterion::Criterion>) {
    use core::hint::black_box;

    use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
    use dashboard_host_validation::sensor_state::SensorState;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::RgbColor as _;
    verify_history();
    let mut state = SensorState::new();
    for i in 0_u64..60 {
        assert!(
            state.update_at(black_box(2.0), false, i.strict_mul(5000)),
            "constant history accepted"
        );
    }
    let before = state.snapshot();
    state.tick(295_001);
    assert_eq!(state.snapshot(), before, "no-sample snapshot unchanged");
    suite.bench_function("sensor_state/no_new_sample_tick_snapshot", |bencher| {
        bencher.iter(|| {
            black_box(&mut state).tick(black_box(295_001));
            black_box(state.snapshot())
        });
    });
    let mut frame = Box::new(FrameBuffer::new());
    let samples = [2.0; 60];
    suite.bench_function("mini_graph/60_samples_constant", |bencher| {
        bencher.iter(|| {
            draw_mini_graph(
                &mut St7789Renderer::new(&mut frame),
                Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
                GraphRing {
                    buffer: black_box(&samples),
                    capacity: 60,
                    start: 0,
                    count: 60,
                },
                (2.0, 2.0),
                |_| Rgb565::WHITE,
            );
            black_box(&frame).as_ptr()
        });
    });
}

/// Asserts repeated no-sample ticks preserve state and a constant graph draws exactly its expected white row.
///
/// # Panics
/// Each constant sample must be accepted and only the expected white row may be drawn.
pub(super) fn verify_history() {
    use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
    use dashboard_host_validation::sensor_state::SensorState;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::{IntoStorage as _, RgbColor as _};
    let mut state = SensorState::new();
    for i in 0_u64..60 {
        assert!(state.update_at(2.0, false, i.strict_mul(5000)), "history seed accepted");
    }
    let before = state.snapshot();
    for _ in 0_i32..8_i32 {
        state.tick(295_001);
        assert_eq!(state.snapshot(), before, "ticks preserve snapshot");
    }
    let mut frame = Box::new(FrameBuffer::new());
    draw_mini_graph(
        &mut St7789Renderer::new(&mut frame),
        Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
        GraphRing {
            buffer: &[2.0; 60],
            capacity: 60,
            start: 0,
            count: 60,
        },
        (2.0, 2.0),
        |_| Rgb565::WHITE,
    );
    for y in 0_usize..240 {
        for x in 0..320 {
            let color = if y == 9 && (2..=61).contains(&x) {
                Rgb565::WHITE
            } else {
                Rgb565::BLACK
            };
            let at = y.strict_mul(320).strict_add(x).strict_mul(2);
            assert_eq!(
                frame.get(at..at.strict_add(2)),
                Some(color.into_storage().to_be_bytes().as_slice()),
                "constant graph pixel"
            );
        }
    }
}
