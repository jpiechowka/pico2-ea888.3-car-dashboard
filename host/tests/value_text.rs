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
//! Independent scaled-glyph/outline oracle and panel-edge admission tests.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Independent scaled-glyph/outline oracle and panel-edge admission tests.
    use core::convert::Infallible;

    use super::checks::{Checked as _, check, check_eq};
    extern crate alloc;
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::widgets::value_text::{draw_fitted_value, fit_value};
    use dashboard_host_validation::{AlignedFrame, colors};
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    use embedded_graphics::text::{Baseline, Text, TextStyleBuilder};

    use self::alloc::collections::BTreeMap;

    /// Unclipped sparse target retaining the final colour of every written coordinate.
    #[derive(Default)]
    struct Pixels(
        /// Signed pixel coordinates preserve writes outside the panel for oracle comparison.
        BTreeMap<(i32, i32), Rgb565>,
    );
    impl OriginDimensions for Pixels {
        /// Returns the advertised landscape size; `draw_iter` deliberately does not clip to it.
        fn size(&self) -> Size { Size::new(320, 240) }
    }
    impl DrawTarget for Pixels {
        /// Native RGB565 values, compared without conversion loss.
        type Color = Rgb565;
        /// Sparse host writes have no recoverable target error.
        type Error = Infallible;

        /// Inserts all `pixels` including off-panel coordinates, replacing earlier
        /// colours at the same point. Returns `Ok(())`; host allocation failure is
        /// outside the target error type.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Rgb565>>,
        {
            for Pixel(point, color) in pixels {
                self.0.extend([((point.x, point.y), color)]);
            }
            Ok(())
        }
    }

    /// Compares enlarged bodies and physical one-pixel outlines against independent nearest-neighbor expansion.
    ///
    /// # Errors
    /// Returns an error for an incorrect scaled glyph or outline thickness.
    #[test]
    fn enlarged_glyphs_match_independent_expansion_and_one_pixel_outline() -> Result<(), String> {
        for (text, size, cap) in [
            ("1.7", Size::new(156, 64), 2),
            ("82C", Size::new(156, 150), 3),
            ("-1000000.000C", Size::new(76, 20), 3),
            ("0.800", Size::new(156, 160), 3),
        ] {
            let layout = fit_value(text, size, cap).checked()?;
            let lane = Rectangle::new(Point::new(7, 31), size);
            for color in [colors::WHITE, colors::BLACK] {
                let mut glyphs = Pixels::default();
                check_eq!(
                    Text::with_text_style(
                        text,
                        Point::zero(),
                        MonoTextStyle::new(layout.font, color),
                        TextStyleBuilder::new().baseline(Baseline::Top).build(),
                    )
                    .draw(&mut glyphs)
                    .map(|cursor| cursor.y),
                    Ok(0_i32)
                );
                // Independent nearest-neighbour oracle, including transparent holes.
                let origin = lane.top_left
                    + Point::new(
                        i32::try_from((size.width - layout.size.width).checked_div(2).checked()? + 1).checked()?,
                        1,
                    );
                let mut body = BTreeMap::new();
                let factor = i32::try_from(layout.scale).checked()?;
                for &(x, y) in glyphs.0.keys() {
                    for dy in 0_i32..factor {
                        for dx in 0_i32..factor {
                            check_eq!(
                                body.insert((origin.x + x * factor + dx, origin.y + y * factor + dy,), color,),
                                None
                            );
                        }
                    }
                }
                let outline = if color == colors::WHITE {
                    colors::BLACK
                } else {
                    colors::WHITE
                };
                let mut expected = BTreeMap::new();
                for &(x, y) in body.keys() {
                    for dy in -1_i32..=1_i32 {
                        for dx in -1_i32..=1_i32 {
                            if cfg!(feature = "simple-outline") && (dx != 1_i32 || !matches!(dy, 0_i32 | 1_i32)) {
                                continue;
                            }
                            if (dx != 0_i32 || dy != 0_i32)
                                && let Some(previous) = expected.insert((x + dx, y + dy), outline)
                            {
                                check_eq!(previous, outline);
                            }
                        }
                    }
                }
                expected.extend(body);
                check!(
                    expected.keys().all(|&(x, y)| lane.contains(Point::new(x, y))),
                    "oracle overflows"
                );
                let mut actual = Pixels::default();
                check_eq!(
                    draw_fitted_value(&mut actual, text, lane, cap, color),
                    layout.size.height
                );
                check_eq!(actual.0, expected, "{text} scale={} color={color:?}", layout.scale);
            }
        }
        Ok(())
    }

    /// Exhausts lane/scale limits for formatted values and verifies invalid or unsupported text writes no pixels.
    ///
    /// # Errors
    /// Returns an error for an overflowing label or drawing from invalid input.
    #[test]
    fn all_formatted_widths_fit_with_outline_and_invalid_inputs_draw_nothing() -> Result<(), String> {
        for text in [
            "--",
            "-0.000C",
            "1000000.000V",
            "-1000000.000C",
            "14503800.000",
            "0.001",
            "99.9",
            "100.0",
        ] {
            for width in [0, 1, 2, 4, 25, 76, 156] {
                for height in [0, 1, 7, 12, 19, 32, 80, 196] {
                    for scale in [0, 1, 2, 3, u32::MAX] {
                        let Some(value) = fit_value(text, Size::new(width, height), scale) else {
                            continue;
                        };
                        let bounds = Text::new(text, Point::zero(), MonoTextStyle::new(value.font, colors::WHITE))
                            .bounding_box();
                        check!(value.scale <= 3 && value.scale <= scale);
                        check!(bounds.size.width * value.scale + 2 <= width);
                        check!(bounds.size.height * value.scale + 2 <= height);
                    }
                }
            }
        }
        for text in ["", "1\n2", "\r", "3\t4", "\u{3bb}", "12345678901234567"] {
            let mut pixels = Pixels::default();
            check_eq!(
                draw_fitted_value(
                    &mut pixels,
                    text,
                    Rectangle::new(Point::zero(), Size::new(156, 200)),
                    3,
                    colors::WHITE
                ),
                0
            );
            check!(pixels.0.is_empty());
        }
        Ok(())
    }

    /// Shared framebuffer clipping matches a sparse unbounded pixel oracle for normal/enlarged values at every edge.
    ///
    /// # Errors
    /// Returns an error for an edge pixel inconsistent with the clipping oracle.
    #[test]
    fn framebuffer_clips_unscaled_and_enlarged_values_at_every_panel_edge() -> Result<(), String> {
        for point in [
            Point::new(-100, -40),
            Point::new(310, 20),
            Point::new(10, 230),
            Point::new(-320, 0),
        ] {
            for cap in [1, 3] {
                let lane = Rectangle::new(point, Size::new(156, 100));
                let mut pixels = Pixels::default();
                let height = draw_fitted_value(&mut pixels, "82C", lane, cap, colors::WHITE);
                check!((1..=lane.size.height).contains(&height));
                let mut frame = AlignedFrame::boxed();
                let mut target = St7789Renderer::new(&mut frame.0);
                target.clear(colors::BLUE).checked()?;
                check_eq!(draw_fitted_value(&mut target, "82C", lane, cap, colors::WHITE), height);
                for y in 0_i32..240_i32 {
                    for x in 0_i32..320_i32 {
                        let color = pixels
                            .0
                            .get(&(x, y))
                            .copied()
                            .unwrap_or(colors::BLUE)
                            .into_storage()
                            .to_be_bytes();
                        let at = usize::try_from((y * 320_i32 + x) * 2_i32).checked()?;
                        check_eq!(frame.0.get(at..at + 2).checked()?, &color);
                    }
                }
            }
        }
        Ok(())
    }

    /// Extreme coordinates/dimensions fail before arithmetic or drawing, leaving the target empty.
    ///
    /// # Errors
    /// Returns an error for a write caused by invalid or unrepresentable coordinates.
    #[test]
    fn unrepresentable_or_nonpanel_lanes_cannot_overflow_coordinate_arithmetic() -> Result<(), String> {
        for lane in [
            Rectangle::new(Point::new(i32::MAX, i32::MAX), Size::new(156, 100)),
            Rectangle::new(Point::new(i32::MIN, i32::MIN), Size::new(156, 100)),
            Rectangle::new(Point::zero(), Size::new(u32::MAX, u32::MAX)),
        ] {
            let mut pixels = Pixels::default();
            check_eq!(draw_fitted_value(&mut pixels, "1.7", lane, 3, colors::WHITE), 0);
            check!(pixels.0.is_empty());
        }
        Ok(())
    }

    /// A compact negative value near the portrait bottom produces visible pixels using the 240-pixel stride.
    ///
    /// # Errors
    /// Returns an error for a missing value at the portrait bottom edge.
    #[test]
    fn portrait_bottom_value_lane_is_visible() -> Result<(), String> {
        let mut frame = AlignedFrame::boxed();
        let mut renderer = St7789Renderer::with_geometry(&mut frame.0, dashboard_config::Geometry::Portrait);
        check!(
            draw_fitted_value(
                &mut renderer,
                "-123.000C",
                Rectangle::new(Point::new(2, 270), Size::new(116, 20)),
                1,
                colors::WHITE
            ) >= 8
        );
        check!(
            frame
                .0
                .get(270 * 240 * 2..290 * 240 * 2)
                .checked()?
                .iter()
                .any(|byte| *byte != 0)
        );
        Ok(())
    }
}
