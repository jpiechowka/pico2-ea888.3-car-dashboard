//! Fixed full/narrow/odd/clipped fill workloads with independent pixel and iterator-work accounting.
use core::cell::Cell;
use core::hint::black_box;
use core::mem::take;
use std::io::Write;

use criterion::{Criterion, Throughput};
use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

use crate::registration::{Fixture as _, Series, measured};

/// Returns label, rectangle, visible pixel count and contiguous iterator-consumption count for each workload.
const fn cases() -> [(&'static str, Rectangle, usize, usize); 4] {
    [
        ("full", Rectangle::new(Point::zero(), Size::new(320, 240)), 76800, 76800),
        (
            "narrow_1px",
            Rectangle::new(Point::new(3, 5), Size::new(1, 200)),
            200,
            200,
        ),
        (
            "odd_x_width",
            Rectangle::new(Point::new(3, 9), Size::new(127, 81)),
            10287,
            10287,
        ),
        (
            "clipped_four_edges",
            Rectangle::new(Point::new(-3, -2), Size::new(329, 245)),
            76800,
            79612,
        ),
    ]
}

/// Returns a deterministic RGB565 pattern from source-pixel `index`, with independently repeating channels.
const fn color(index: usize) -> Rgb565 {
    Rgb565::new(
        index.to_le_bytes()[0] & 31,
        index.div_euclid(7).to_le_bytes()[0] & 63,
        index.div_euclid(13).to_le_bytes()[0] & 31,
    )
}

/// Fills `rect` in landscape `frame`; `solid` chooses green or the deterministic source-index pattern.
/// Returns the rendered buffer for pixel verification and keeps untouched pixels intact.
///
/// # Errors
/// A dimension does not fit the host or the renderer rejects the fill.
fn draw<'frame>(
    frame: &'frame mut FrameBuffer,
    rect: &Rectangle,
    solid: bool,
) -> Result<&'frame FrameBuffer, String> {
    let mut display = St7789Renderer::new(frame);
    if solid {
        display
            .fill_solid(black_box(rect), black_box(Rgb565::GREEN))
            .checked()?;
    } else {
        let count = usize::try_from(rect.size.width)
            .checked()?
            .checked_mul(usize::try_from(rect.size.height).checked()?)
            .checked()?;
        display
            .fill_contiguous(black_box(rect), (0..black_box(count)).map(color))
            .checked()?;
    }
    Ok(black_box(frame))
}

/// Asserts every workload's complete pixels and source-iterator consumption against a coordinate oracle.
///
/// # Panics
/// A rejected fill or mismatch in pixels or iterator consumption fails the fixture.
pub(crate) fn verify() {
    let run = || -> Result<(), String> {
        for (label, rect, written, consumed) in cases() {
            for solid in [true, false] {
                let mut frame = Box::new(FrameBuffer::new());
                let rendered = draw(&mut frame, &rect, solid)?;
                let mut pixels = 0_usize;
                // Independent coordinate oracle, including every untouched pixel.
                for y in 0_i32..240_i32 {
                    for x in 0_i32..320_i32 {
                        let sx = x.strict_sub(rect.top_left.x);
                        let sy = y.strict_sub(rect.top_left.y);
                        let expected = if sx >= 0_i32
                            && sy >= 0_i32
                            && sx < i32::try_from(rect.size.width).checked()?
                            && sy < i32::try_from(rect.size.height).checked()?
                        {
                            pixels = pixels.strict_add(1);
                            if solid {
                                Rgb565::GREEN
                            } else {
                                color(
                                    usize::try_from(sy)
                                        .checked()?
                                        .strict_mul(usize::try_from(rect.size.width).checked()?)
                                        .strict_add(usize::try_from(sx).checked()?),
                                )
                            }
                        } else {
                            Rgb565::BLACK
                        };
                        let at = usize::try_from(y)
                            .checked()?
                            .strict_mul(320)
                            .strict_add(usize::try_from(x).checked()?)
                            .strict_mul(2);
                        assert_eq!(
                            rendered.get(at..at.strict_add(2)),
                            Some(expected.into_storage().to_be_bytes().as_slice()),
                            "{label}, {solid}, ({x},{y})"
                        );
                    }
                }
                assert_eq!(pixels, written, "visible pixel count");
                if !solid {
                    let count = Cell::new(0_usize);
                    let colors = (0..usize::try_from(rect.size.width)
                        .checked()?
                        .strict_mul(usize::try_from(rect.size.height).checked()?))
                        .map(color)
                        .inspect(|_| count.set(count.get().strict_add(1)));
                    let mut counted = Box::new(FrameBuffer::new());
                    St7789Renderer::new(&mut counted)
                        .fill_contiguous(&rect, colors)
                        .checked()?;
                    assert_eq!(count.get(), consumed, "{label} source iterator consumption");
                    assert_eq!(counted, frame, "iterator counting preserves pixels");
                }
            }
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "verify fixture");
}

/// Registers verified fills with `suite`, reporting visible output-byte throughput and exact source work to `report`.
///
/// # Panics
/// The coordinate and iterator checks must pass before any measured fill.
pub(super) fn benchmarks<Output>(
    suite: &mut Series<'_, Criterion>,
    report: &mut Output,
) where
    Output: Write,
{
    let mut run = || -> Result<(), String> {
        verify();
        for solid in [true, false] {
            let prefix = if solid { "fill_solid" } else { "fill_contiguous" };
            let (runner, names) = suite.parts();
            let mut live = runner.map(|criterion| criterion.benchmark_group(prefix));
            let mut group = Series::new(live.as_mut());
            for (label, rect, written, consumed) in cases() {
                writeln!(
                    report,
                    "WORK fill {label}: written_pixels={written} contiguous_source_elements={consumed}"
                )
                .checked()?;
                let byte_count = u64::try_from(written).checked()?.strict_mul(2);
                group.configure(|settings| settings.throughput(Throughput::Bytes(byte_count)));
                let mut frame = Box::new(FrameBuffer::new());
                group.bench_function(label, |bencher| {
                    bencher.iter(|| {
                        measured(|| Ok(draw(black_box(&mut frame), black_box(&rect), black_box(solid))?.as_ptr()));
                    });
                });
            }
            let entries = take(group.parts().1);
            drop(group);
            names.extend(entries.into_iter().map(|name| format!("{prefix}/{name}")));
            if let Some(owner) = live {
                owner.finish();
            }
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "benchmarks fixture");
}
