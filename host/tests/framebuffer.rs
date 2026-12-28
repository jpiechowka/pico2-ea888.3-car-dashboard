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
//! Production framebuffer byte order, bounded clipping and exact source-iterator consumption.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Production framebuffer byte order, bounded clipping and exact source-iterator consumption.
    use super::checks::{Checked as _, check, check_eq};
    extern crate alloc;
    use core::iter;

    use self::alloc::vec::IntoIter;
    /// Finite source with an exact poll budget, including the first exhaustion.
    struct CountedColors {
        /// Unconsumed deterministic RGB565 source.
        source: IntoIter<Rgb565>,
        /// Permitted calls left before a renderer over-read.
        remaining: usize,
    }
    impl Iterator for CountedColors {
        /// One synthetic source pixel.
        type Item = Rgb565;

        /// Return the next pixel or the first permitted end of input.
        ///
        /// # Panics
        /// Fails immediately if clipping requested a pixel beyond the allowed poll count.
        fn next(&mut self) -> Option<Rgb565> {
            assert!(self.remaining > 0, "renderer over-read its color source");
            self.remaining = self.remaining.strict_sub(1);
            self.source.next()
        }
    }
    use dashboard_host_validation::renderer::{FrameBuffer, HEIGHT, St7789Renderer, WIDTH};
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;

    /// Fixed storage size/alignment and full clears preserve big-endian panel RGB565 for all primary colours.
    ///
    /// # Errors
    /// Returns an error for changed storage dimensions, alignment or cleared pixel bytes.
    #[test]
    fn storage_is_fixed_size_aligned_and_clear_writes_big_endian_pixels() -> Result<(), String> {
        check_eq!(size_of::<FrameBuffer>(), WIDTH * HEIGHT * 2);
        check!(align_of::<FrameBuffer>() >= 4);
        let mut buffer = Box::new(FrameBuffer::new());
        check_eq!(buffer.as_ptr().align_offset(4), 0);
        for color in [Rgb565::BLACK, Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE] {
            St7789Renderer::new(&mut buffer).clear_buffer(color);
            let expected = color.into_storage().to_be_bytes();
            check!(buffer.as_chunks::<2>().0.iter().all(|pixel| *pixel == expected));
        }
        Ok(())
    }

    /// Deterministic random clipped rectangles and short sources match an independent per-coordinate colour oracle.
    ///
    /// # Errors
    /// Returns an error for a clipped pixel differing from the coordinate reference.
    #[test]
    fn clipped_contiguous_pixels_match_independent_coordinate_reference() -> Result<(), String> {
        let mut seed = 0x1234_5678_u32;
        for _ in 0_i32..200_i32 {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                seed
            };
            let x = i32::try_from(next().checked_rem(400).checked()?).checked()? - 40_i32;
            let y = i32::try_from(next().checked_rem(320).checked()?).checked()? - 40_i32;
            let w = next().checked_rem(60).checked()?;
            let height = next().checked_rem(60).checked()?;
            let count = next().checked_rem(w * height + 1).checked()?;
            let color = |index: u32| {
                let low = index.to_le_bytes()[0];
                Rgb565::new(low & 31, low & 63, (index >> 5_u8).to_le_bytes()[0] & 31)
            };
            let mut buffer = Box::new(FrameBuffer::new());
            St7789Renderer::new(&mut buffer)
                .fill_contiguous(
                    &Rectangle::new(Point::new(x, y), Size::new(w, height)),
                    (0..count).map(color),
                )
                .checked()?;
            for py in 0..HEIGHT {
                for px in 0..WIDTH {
                    let sx = i32::try_from(px).checked()? - x;
                    let sy = i32::try_from(py).checked()? - y;
                    let index = i64::from(sy) * i64::from(w) + i64::from(sx);
                    let expected = if sx >= 0_i32
                        && sy >= 0_i32
                        && sx < i32::try_from(w).checked()?
                        && sy < i32::try_from(height).checked()?
                        && index < i64::from(count)
                    {
                        color(u32::try_from(index).checked()?).into_storage()
                    } else {
                        0
                    };
                    let offset = (py * WIDTH + px) * 2;
                    check_eq!(
                        u16::from_be_bytes(buffer.get(offset..offset + 2).checked()?.try_into().checked()?),
                        expected,
                        "rect=({x},{y},{w},{height}), count={count}, pixel=({px},{py})"
                    );
                }
            }
        }
        Ok(())
    }

    /// Odd/even widths at the final panel row write only their clipped pixels, including zero-width spans.
    ///
    /// # Errors
    /// Returns an error for a solid fill crossing an odd row edge.
    #[test]
    fn solid_fill_handles_odd_row_edges_without_touching_neighbours() -> Result<(), String> {
        for x in [0_i32, 1_i32, 2_i32, 317_i32, 318_i32, 319_i32] {
            for width in [0, 1, 2, 3, 4, 5] {
                let mut buffer = Box::new(FrameBuffer::new());
                St7789Renderer::new(&mut buffer)
                    .fill_solid(&Rectangle::new(Point::new(x, 239), Size::new(width, 2)), Rgb565::WHITE)
                    .checked()?;
                for py in 0..HEIGHT {
                    for px in 0..WIDTH {
                        let offset = (py * WIDTH + px) * 2;
                        let value = u16::from_be_bytes(buffer.get(offset..offset + 2).checked()?.try_into().checked()?);
                        check_eq!(
                            value,
                            if py == 239
                                && px >= usize::try_from(x).checked()?
                                && px < usize::try_from(x).checked()? + usize::try_from(width).checked()?
                            {
                                u16::MAX
                            } else {
                                0
                            }
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Solid fill handles row alignment, negative origins and overrun against a sentinel-filled independent reference.
    ///
    /// # Errors
    /// Returns an error for a nonzero pixel or alignment mismatch across rows.
    #[test]
    fn solid_spans_match_nonzero_pixels_across_rows_and_alignments() -> Result<(), String> {
        for (x, y, width, height) in [
            (0_i32, 0_i32, 320, 1),
            (0_i32, 1_i32, 320, 3),
            (0_i32, 239_i32, 320, 2),
            (-7_i32, 238_i32, 400, 9),
            (-3_i32, -2_i32, 329, 245),
            (1_i32, 6_i32, 1, 3),
            (2_i32, 6_i32, 3, 3),
            (317_i32, 237_i32, 9, 4),
            (319_i32, 0_i32, 1, 1),
            (3_i32, 5_i32, 126, 4),
            (2_i32, 9_i32, 128, 3),
        ] {
            for color in [Rgb565::new(7, 41, 19), Rgb565::RED, Rgb565::BLUE] {
                let mut buffer = Box::<FrameBuffer>::default();
                buffer.fill(0xA5);
                St7789Renderer::new(&mut buffer)
                    .fill_solid(&Rectangle::new(Point::new(x, y), Size::new(width, height)), color)
                    .checked()?;
                for py in 0..HEIGHT {
                    for px in 0..WIDTH {
                        let inside = i64::try_from(px).checked()? >= i64::from(x)
                            && (i64::try_from(px).checked()?) < i64::from(x) + i64::from(width)
                            && i64::try_from(py).checked()? >= i64::from(y)
                            && (i64::try_from(py).checked()?) < i64::from(y) + i64::from(height);
                        let expected = if inside {
                            color.into_storage().to_be_bytes()
                        } else {
                            [0xA5; 2]
                        };
                        let at = (py * WIDTH + px) * 2;
                        check_eq!(
                            buffer.get(at..at + 2).checked()?,
                            &expected,
                            "rect=({x},{y},{width},{height}), pixel=({px},{py}), color={color:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Extreme/unrepresentable geometry leaves bytes unchanged and cannot even poll the supplied colour iterator.
    ///
    /// # Errors
    /// Returns an error for an invalid geometry consuming excess colors or writing pixels.
    #[test]
    fn unrepresentable_geometry_cannot_overflow_or_consume_unbounded_colors() -> Result<(), String> {
        for rect in [
            Rectangle::new(Point::new(i32::MAX, 0), Size::new(1, 1)),
            Rectangle::new(Point::new(0, i32::MAX), Size::new(1, 1)),
            Rectangle::new(Point::new(i32::MAX, i32::MAX), Size::new(u32::MAX, u32::MAX)),
            Rectangle::new(Point::new(i32::MIN, i32::MIN), Size::new(u32::MAX, u32::MAX)),
            Rectangle::new(Point::new(-1, -1), Size::new(u32::MAX, u32::MAX)),
        ] {
            let mut buffer = Box::new(FrameBuffer::new());
            let mut renderer = St7789Renderer::new(&mut buffer);
            renderer.fill_solid(&rect, Rgb565::WHITE).checked()?;
            let mut colors = CountedColors {
                source: Vec::new().into_iter(),
                remaining: 0,
            };
            renderer.fill_contiguous(&rect, &mut colors).checked()?;
            check_eq!(colors.remaining, 0, "invalid geometry consumed colors");
            check!(buffer.iter().all(|byte| *byte == 0));
        }
        Ok(())
    }

    /// Clipped source consumption stops exactly after the final needed value or first exhaustion, without extra next
    /// calls.
    ///
    /// # Errors
    /// Returns an error for an incorrect source count or clipping boundary.
    #[test]
    fn contiguous_fill_preserves_consumption_at_clipping_and_exhaustion_boundaries() -> Result<(), String> {
        // An extra next(), a missing row skip, or a write after exhaustion must fail.
        for (x, y, width, height) in [
            (-2_i32, -1_i32, 5, 4),
            (318_i32, 238_i32, 5, 4),
            (-2_i32, 238_i32, 324, 4),
            (3_i32, 7_i32, 3, 2),
            (320_i32, 0_i32, 3, 2),
            (0_i32, 240_i32, 3, 2),
            (0_i32, 0_i32, 0, 2),
        ] {
            let source_index = |px: usize, py: usize| -> Result<Option<usize>, String> {
                let sx = i64::try_from(px).checked()? - i64::from(x);
                let sy = i64::try_from(py).checked()? - i64::from(y);
                if sx >= 0 && sy >= 0 && sx < i64::from(width) && sy < i64::from(height) {
                    return Ok(Some(usize::try_from(sy * i64::from(width) + sx).checked()?));
                }
                Ok(None)
            };
            let mut first = usize::MAX;
            let mut required = 0;
            for py in 0..HEIGHT {
                for px in 0..WIDTH {
                    if let Some(position) = source_index(px, py)? {
                        first = first.min(position);
                        required = required.max(position + 1);
                    }
                }
            }
            if required == 0 {
                first = 0;
            }
            let color = |index: usize| -> Result<Rgb565, String> {
                Ok(Rgb565::new(
                    index.to_le_bytes()[0] & 31,
                    index.checked_div(3).checked()?.to_le_bytes()[0] & 63,
                    index.checked_div(7).checked()?.to_le_bytes()[0] & 31,
                ))
            };
            for available in [
                0,
                first.saturating_sub(1),
                first,
                first + 1,
                first + 2,
                first + 3,
                usize::try_from(width).checked()? - usize::from(width > 0),
                usize::try_from(width).checked()?,
                usize::try_from(width).checked()? + 1,
                required.saturating_sub(1),
                required,
                required + 1,
            ] {
                let expected_calls = required.min(available + 1);
                let mut buffer = Box::<FrameBuffer>::default();
                buffer.fill(0xA5);
                let palette = (0..available).map(color).collect::<Result<Vec<_>, String>>()?;
                let mut colors = CountedColors {
                    source: palette.into_iter(),
                    remaining: expected_calls,
                };
                St7789Renderer::new(&mut buffer)
                    .fill_contiguous(&Rectangle::new(Point::new(x, y), Size::new(width, height)), &mut colors)
                    .checked()?;
                check_eq!(colors.remaining, 0, "source consumption for {available} colors");
                for py in 0..HEIGHT {
                    for px in 0..WIDTH {
                        let expected = source_index(px, py)?
                            .filter(|index| *index < available)
                            .map(color)
                            .transpose()?
                            .map_or([0xA5; 2], |pixel| pixel.into_storage().to_be_bytes());
                        let at = (py * WIDTH + px) * 2;
                        check_eq!(
                            buffer.get(at..at + 2).checked()?,
                            &expected,
                            "pixel=({px},{py}), available={available}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Both orientations expose packed row widths and exactly bound final-row/final-pixel access in the same storage.
    ///
    /// # Errors
    /// Returns an error for an incorrect row stride or last-pixel bound.
    #[test]
    fn both_geometries_use_packed_rows_and_bound_last_pixel() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in Geometry::ALL {
            let mut buffer = Box::<FrameBuffer>::default();
            let mut renderer = St7789Renderer::with_geometry(&mut buffer, geometry);
            check_eq!(renderer.geometry(), geometry);
            check_eq!(
                renderer.size(),
                Size::new(geometry.width().into(), geometry.height().into())
            );
            check_eq!(
                renderer.row_bytes_mut(0).checked()?.len(),
                usize::from(geometry.width()) * 2
            );
            renderer
                .row_bytes_mut(usize::from(geometry.height()) - 1)
                .checked()?
                .fill(0x55);
            check!(renderer.row_bytes_mut(usize::from(geometry.height())).is_none());
            renderer
                .draw_iter([Pixel(
                    Point::new(i32::from(geometry.width()) - 1, i32::from(geometry.height()) - 1),
                    Rgb565::RED,
                )])
                .checked()?;
            check_eq!(
                buffer.get(buffer.len() - 2..).checked()?,
                &Rgb565::RED.into_storage().to_be_bytes()
            );
            check!(
                buffer
                    .get(..buffer.len() - usize::from(geometry.width()) * 2)
                    .checked()?
                    .iter()
                    .all(|byte| *byte == 0)
            );
        }
        Ok(())
    }

    /// Solid and contiguous fills agree with independent clipping at portrait's bottom-right corner.
    ///
    /// # Errors
    /// Returns an error for a bottom-row fill differing from the portrait reference.
    #[test]
    fn portrait_clipped_bottom_rows_match_reference_for_solid_and_contiguous() -> Result<(), String> {
        use dashboard_config::Geometry;
        for contiguous in [false, true] {
            let mut buffer = Box::<FrameBuffer>::default();
            let mut renderer = St7789Renderer::with_geometry(&mut buffer, Geometry::Portrait);
            let area = Rectangle::new(Point::new(237, 318), Size::new(7, 5));
            if contiguous {
                renderer.fill_contiguous(&area, iter::repeat(Rgb565::GREEN)).checked()?;
            } else {
                renderer.fill_solid(&area, Rgb565::GREEN).checked()?;
            }
            for y in 0..320 {
                for x in 0..240 {
                    let at = (y * 240 + x) * 2;
                    let expected = if y >= 318 && x >= 237 {
                        Rgb565::GREEN
                    } else {
                        Rgb565::BLACK
                    };
                    check_eq!(
                        buffer.get(at..at + 2).checked()?,
                        &expected.into_storage().to_be_bytes()
                    );
                }
            }
        }
        Ok(())
    }
}
