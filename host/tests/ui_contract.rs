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
//! Header cache identity, clipped RGB565 source alignment, exact labels and sparse graph pixel contracts.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the expected pixels, text or repaint bounds against the recorded scenarios.
    use dashboard_host_validation::render::{FpsMode, RenderState};
    use dashboard_host_validation::renderer::St7789Renderer;
    use dashboard_host_validation::{AlignedFrame, primitives, ui, widgets};
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    use embedded_graphics::text::Text;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a black landscape frame with `colors` consumed in `rect` source order under renderer clipping.
    /// Rendering is infallible; short streams leave untouched pixels black.
    ///
    /// # Errors
    /// Propagates any renderer failure while filling the black frame.
    fn draw_colors(
        rect: Rectangle,
        colors: impl IntoIterator<Item = Rgb565>,
    ) -> Result<Box<AlignedFrame>, String> {
        let mut frame = AlignedFrame::boxed();
        St7789Renderer::new(&mut frame.0)
            .fill_contiguous(&rect, colors)
            .checked()?;
        Ok(frame)
    }

    /// Changing visible header content invalidates both physical buffers even under alternating rendering.
    ///
    /// # Panics
    /// Fails if either old buffer skips its required header update.
    #[test]
    fn a_changed_header_invalidates_both_alternating_frames() {
        let mut state = RenderState::new();
        for buffer in [0, 1] {
            state.mark_display_cleared();
            assert!(state.check_header_dirty(buffer, FpsMode::Instant, 40.0, 40.0));
            state.end_frame();
        }
        for buffer in [0, 1] {
            assert!(
                state.check_header_dirty(buffer, FpsMode::Instant, 41.0, 40.0),
                "buffer {buffer} must receive the updated header"
            );
            state.end_frame();
        }
    }

    /// Repeated render order cannot transfer one physical buffer's header validity to the other.
    ///
    /// # Panics
    /// Fails if repeated draws consume another buffer's pending repaint.
    #[test]
    fn header_cache_tracks_buffers_independently_when_render_order_repeats() {
        let mut state = RenderState::new();
        assert!(state.check_header_dirty(0, FpsMode::Combined, 40.0, 39.0));
        state.end_frame();
        assert!(!state.check_header_dirty(0, FpsMode::Combined, 40.0, 39.0));
        state.end_frame();
        assert!(state.check_header_dirty(1, FpsMode::Combined, 40.0, 39.0));
        state.end_frame();
        assert!(state.check_header_dirty(0, FpsMode::Combined, 41.0, 39.0));
        state.end_frame();
        assert!(state.check_header_dirty(1, FpsMode::Combined, 41.0, 39.0));
        state.end_frame();
        assert!(!state.check_header_dirty(1, FpsMode::Combined, 41.0, 39.0));
    }

    /// Invalid buffer IDs conservatively request redraw without marking a valid buffer current.
    ///
    /// # Panics
    /// Fails if an unknown buffer reuses cached text or disturbs either valid buffer.
    #[test]
    fn unknown_header_buffer_id_fails_open_without_corrupting_valid_cache() {
        let mut state = RenderState::new();
        assert!(state.check_header_dirty(usize::MAX, FpsMode::Instant, 1.0, 0.0));
        state.end_frame();
        assert!(state.check_header_dirty(0, FpsMode::Instant, 1.0, 0.0));
    }

    /// Header dirtiness follows the selected FPS mode's rounded visible text, excluding hidden values.
    ///
    /// # Panics
    /// Fails on a repaint decision inconsistent with the visible FPS values.
    #[test]
    fn header_only_tracks_values_visible_in_each_fps_mode() {
        let mut state = RenderState::new();
        assert!(state.check_header_dirty(0, FpsMode::Off, 40.0, 39.0));
        state.end_frame();
        assert!(!state.check_header_dirty(0, FpsMode::Off, 80.0, 79.0));
        assert!(state.check_header_dirty(0, FpsMode::Instant, 80.0, 79.0));
        state.end_frame();
        assert!(!state.check_header_dirty(0, FpsMode::Instant, 80.2, 99.0));
        assert!(!state.check_header_dirty(0, FpsMode::Instant, 80.5, 99.0));
        assert!(state.check_header_dirty(0, FpsMode::Instant, 80.6, 99.0));
        state.end_frame();
        assert!(state.check_header_dirty(0, FpsMode::Average, 80.5, 99.0));
        state.end_frame();
        assert!(!state.check_header_dirty(0, FpsMode::Average, 5.0, 99.2));
        assert!(state.check_header_dirty(0, FpsMode::Combined, 5.0, 99.2));
        state.end_frame();
        assert!(state.check_header_dirty(0, FpsMode::Combined, 5.0, 100.0));
    }

    /// Removing a popup or clearing display pixels invalidates otherwise unchanged header content.
    ///
    /// # Panics
    /// Fails if the header cache survives an overlapping popup or display clear.
    #[test]
    fn popup_and_display_clear_force_header_redraw() {
        let mut state = RenderState::new();
        assert!(state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0));
        state.end_frame();
        assert!(!state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0));
        state.update_popup(Some(1));
        state.end_frame();
        state.update_popup(None);
        assert!(state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0));
        state.end_frame();
        state.mark_display_cleared();
        assert!(state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0));
    }

    /// Left clipping skips hidden source colors instead of shifting them into the first visible column.
    ///
    /// # Errors
    /// Returns a fill failure or a left-clipped source column mismatch.
    #[test]
    fn left_clipping_keeps_the_original_source_column() -> Result<(), String> {
        let frame = draw_colors(
            Rectangle::new(Point::new(-1, 0), Size::new(3, 1)),
            [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE],
        )?;
        check_eq!(frame.pixel(0, 0), Rgb565::GREEN.into_storage());
        check_eq!(frame.pixel(1, 0), Rgb565::BLUE.into_storage());
        Ok(())
    }

    /// Right clipping consumes the hidden tail color before starting the next source row.
    ///
    /// # Errors
    /// Returns a fill failure or a right-clipped pixel carried into a later row.
    #[test]
    fn right_clipping_discards_the_hidden_pixel_before_the_next_row() -> Result<(), String> {
        let frame = draw_colors(
            Rectangle::new(Point::new(319, 0), Size::new(2, 2)),
            [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE],
        )?;
        check_eq!(frame.pixel(319, 0), Rgb565::RED.into_storage());
        check_eq!(frame.pixel(319, 1), Rgb565::BLUE.into_storage());
        Ok(())
    }

    /// Top clipping skips a complete source row before copying visible colors.
    ///
    /// # Errors
    /// Returns a fill failure or a visible pixel from the hidden first row.
    #[test]
    fn top_clipping_discards_an_entire_source_row() -> Result<(), String> {
        let frame = draw_colors(
            Rectangle::new(Point::new(3, -1), Size::new(2, 2)),
            [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE],
        )?;
        check_eq!(frame.pixel(3, 0), Rgb565::BLUE.into_storage());
        check_eq!(frame.pixel(4, 0), Rgb565::WHITE.into_storage());
        Ok(())
    }

    /// Bottom clipping retains only the first visible row without wrapping off-screen colors.
    ///
    /// # Errors
    /// Returns a fill failure or a wrong source row at the lower screen edge.
    #[test]
    fn bottom_clipping_keeps_only_the_first_source_row() -> Result<(), String> {
        let frame = draw_colors(
            Rectangle::new(Point::new(3, 239), Size::new(2, 2)),
            [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE],
        )?;
        check_eq!(frame.pixel(3, 239), Rgb565::RED.into_storage());
        check_eq!(frame.pixel(4, 239), Rgb565::GREEN.into_storage());
        Ok(())
    }

    /// Four-corner clipping preserves each visible pixel's original 3x3 source index.
    ///
    /// # Errors
    /// Returns an invalid source index or visible pixel mapped to the wrong input coordinate.
    #[test]
    fn clipped_rgb565_rows_keep_their_original_source_positions() -> Result<(), String> {
        let colors = [
            Rgb565::RED,
            Rgb565::GREEN,
            Rgb565::BLUE,
            Rgb565::WHITE,
            Rgb565::YELLOW,
            Rgb565::CYAN,
            Rgb565::MAGENTA,
            Rgb565::BLACK,
            Rgb565::RED,
        ];
        for (left, top) in [
            (-1_i32, -1_i32),
            (318_i32, -1_i32),
            (-1_i32, 238_i32),
            (318_i32, 238_i32),
        ] {
            let rect = Rectangle::new(Point::new(left, top), Size::new(3, 3));
            let frame = draw_colors(rect, colors)?;
            for source_y in 0_i32..3_i32 {
                for source_x in 0_i32..3_i32 {
                    let screen_x = left + source_x;
                    let screen_y = top + source_y;
                    if (0_i32..320_i32).contains(&screen_x) && (0_i32..240_i32).contains(&screen_y) {
                        let expected = colors
                            .get(usize::try_from(source_y * 3_i32 + source_x).checked()?)
                            .checked()?
                            .into_storage();
                        check_eq!(
                            frame.pixel(
                                usize::try_from(screen_x).checked()?,
                                usize::try_from(screen_y).checked()?
                            ),
                            expected,
                            "source ({source_x},{source_y}), rect at ({left},{top})"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Rectangles wholly outside each display edge leave the entire black framebuffer unchanged.
    ///
    /// # Errors
    /// Returns a fill failure or a changed pixel for an entirely off-screen rectangle.
    #[test]
    fn completely_outside_contiguous_fill_leaves_the_frame_untouched() -> Result<(), String> {
        for rect in [
            Rectangle::new(Point::new(-5, 0), Size::new(3, 3)),
            Rectangle::new(Point::new(320, 0), Size::new(3, 3)),
            Rectangle::new(Point::new(0, -5), Size::new(3, 3)),
            Rectangle::new(Point::new(0, 240), Size::new(3, 3)),
        ] {
            let frame = draw_colors(rect, [Rgb565::RED; 9])?;
            check!(frame.0.iter().all(|byte| *byte == 0), "rect={rect:?}");
        }
        Ok(())
    }

    /// A short clipped stream cannot reuse its final hidden pixel for missing visible source elements.
    ///
    /// # Errors
    /// Returns a fill failure or a pixel written after its source was exhausted.
    #[test]
    fn truncated_clipped_color_stream_never_reuses_a_hidden_pixel() -> Result<(), String> {
        let mut frame = AlignedFrame::boxed();
        St7789Renderer::new(&mut frame.0)
            .fill_contiguous(
                &Rectangle::new(Point::new(-1, 4), Size::new(3, 2)),
                [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE],
            )
            .checked()?;
        check_eq!(frame.pixel(0, 4), Rgb565::GREEN.into_storage());
        check_eq!(frame.pixel(1, 4), Rgb565::BLUE.into_storage());
        check_eq!(frame.pixel(0, 5), 0);
        check_eq!(frame.pixel(1, 5), 0);
        Ok(())
    }

    /// Red/blue framebuffer bytes decode as the panel's big-endian RGB565 words.
    ///
    /// # Errors
    /// Returns a fill failure or incorrect RGB565 byte order.
    #[test]
    fn unclipped_rgb565_is_big_endian_on_the_wire() -> Result<(), String> {
        let frame = draw_colors(
            Rectangle::new(Point::new(10, 10), Size::new(2, 1)),
            [Rgb565::RED, Rgb565::BLUE],
        )?;
        check_eq!(frame.pixel(10, 10), 0xF800);
        check_eq!(frame.pixel(11, 10), 0x001F);
        Ok(())
    }

    /// Odd-aligned and clipped solid fills equal an independent rectangle-containment oracle for every display pixel.
    ///
    /// # Errors
    /// Returns a failed coordinate conversion or pixel differing from rectangle containment.
    #[test]
    fn solid_fill_matches_a_pixel_reference_at_odd_and_clipped_edges() -> Result<(), String> {
        for (x, width) in [(-1_i32, 4), (1_i32, 1), (1_i32, 4), (318_i32, 4)] {
            let mut frame = AlignedFrame::boxed();
            let rect = Rectangle::new(Point::new(x, 2), Size::new(width, 3));
            St7789Renderer::new(&mut frame.0)
                .fill_solid(&rect, Rgb565::RED)
                .checked()?;
            for y in 0..240 {
                for col in 0..320 {
                    let expected = u16::from(
                        rect.contains(Point::new(i32::try_from(col).checked()?, i32::try_from(y).checked()?)),
                    ) * 0xF800;
                    check_eq!(frame.pixel(col, y), expected, "rect={rect:?}, pixel={col},{y}");
                }
            }
        }
        Ok(())
    }

    /// Compares the rendered peak label for canonical `max_boost_bar` and unit toggle `psi` to independently drawn
    /// `expected`. Panics on any pixel mismatch in the label bounds.
    ///
    /// # Panics
    /// Fails when any rendered label pixel differs from the independent expected glyphs.
    fn assert_boost_peak_text(
        expected: &str,
        psi: bool,
        max_boost_bar: f32,
    ) {
        let mut actual = AlignedFrame::boxed();
        let mut reference = AlignedFrame::boxed();
        widgets::draw_boost_cell(
            &mut St7789Renderer::new(&mut actual.0),
            widgets::CellBounds {
                left: 0,
                top: 26,
                width: 80,
                height: 107,
            },
            1.0,
            max_boost_bar,
            widgets::BoostDisplay {
                show_psi: psi,
                show_easter_egg: false,
                blink_on: true,
                shake_offset: 0,
            },
        );
        assert_eq!(
            Text::with_text_style(expected, Point::new(40, 125), ui::LABEL_STYLE_ORANGE, ui::CENTERED)
                .draw(&mut St7789Renderer::new(&mut reference.0))
                .map(|cursor| cursor.y),
            Ok(125_i32)
        );
        for y in 116..132 {
            for x in 2..78 {
                assert_eq!(
                    actual.pixel(x, y),
                    reference.pixel(x, y),
                    "expected peak label {expected} at {x},{y}"
                );
            }
        }
    }

    /// The bar maximum label retains two decimal places and the MAX prefix.
    ///
    /// # Panics
    /// Fails if the rendered peak differs from the expected bar label.
    #[test]
    fn bar_peak_label_is_preserved() { assert_boost_peak_text("MAX 2.00", false, 2.0); }

    /// The PSI maximum label converts a canonical two-bar peak before one-decimal formatting.
    ///
    /// # Panics
    /// Fails if the rendered peak differs from the expected converted PSI label.
    #[test]
    fn psi_peak_label_converts_the_canonical_bar_value() { assert_boost_peak_text("MAX 29.0", true, 2.0); }

    /// A small canonical peak rounds only after conversion to PSI.
    ///
    /// # Panics
    /// Fails if the converted peak loses the expected PSI precision.
    #[test]
    fn psi_peak_label_rounds_small_bar_values_after_conversion() { assert_boost_peak_text("MAX 1.5", true, 0.1); }

    /// The newest impulse still affects pixels when the graph history reaches full capacity.
    ///
    /// # Panics
    /// Fails when the newest impulse disappears from the full graph.
    #[test]
    fn newest_graph_impulse_is_visible_at_full_history_capacity() {
        let mut samples = [0.0_f32; 60];
        let mut steady = AlignedFrame::boxed();
        let mut impulse = AlignedFrame::boxed();
        primitives::draw_mini_graph(
            &mut St7789Renderer::new(&mut steady.0),
            Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
            primitives::GraphRing {
                buffer: &samples,
                capacity: 60,
                start: 0,
                count: 60,
            },
            (0.0, 100.0),
            |_| Rgb565::WHITE,
        );
        samples[59] = 100.0;
        primitives::draw_mini_graph(
            &mut St7789Renderer::new(&mut impulse.0),
            Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
            primitives::GraphRing {
                buffer: &samples,
                capacity: 60,
                start: 0,
                count: 60,
            },
            (0.0, 100.0),
            |_| Rgb565::WHITE,
        );
        assert!(steady.0 != impulse.0, "newest impulse must change graph pixels");
    }

    /// Every partial/wrapped ring count places its newest valid point at the rightmost padded graph coordinate.
    ///
    /// # Errors
    /// Returns an invalid ring index or a missing graph endpoint or spike.
    #[test]
    fn newest_graph_point_reaches_right_edge_at_every_partial_and_wrapped_count() -> Result<(), String> {
        for count in 1..=60 {
            for start in [0_usize, 17, 59] {
                let mut samples = [f32::NAN; 60];
                *samples
                    .get_mut((start + count - 1).checked_rem(60).checked()?)
                    .checked()? = 100.0;
                let mut frame = AlignedFrame::boxed();
                primitives::draw_mini_graph(
                    &mut St7789Renderer::new(&mut frame.0),
                    Rectangle::new(Point::new(10, 20), Size::new(64, 20)),
                    primitives::GraphRing {
                        buffer: &samples,
                        capacity: 60,
                        start,
                        count,
                    },
                    (0.0, 100.0),
                    |_| Rgb565::WHITE,
                );
                // Graph padding is two pixels; inclusive right edge is x+w-3.
                check_eq!(frame.pixel(71, 22), 0xFFFF, "count={count}, start={start}");
            }
        }
        Ok(())
    }

    /// Returns a black frame with a 64x20 white graph over 0..100 using `samples`, ring capacity `size`, oldest `start`
    /// and `count`. Invalid ring metadata draws nothing; NaNs remain gaps.
    fn graph_frame(
        samples: &[f32],
        size: usize,
        start: usize,
        count: usize,
    ) -> Box<AlignedFrame> {
        let mut frame = AlignedFrame::boxed();
        primitives::draw_mini_graph(
            &mut St7789Renderer::new(&mut frame.0),
            Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
            primitives::GraphRing {
                buffer: samples,
                capacity: size,
                start,
                count,
            },
            (0.0, 100.0),
            |_| Rgb565::WHITE,
        );
        frame
    }

    /// A two-point graph includes the second endpoint rather than stopping after its first sample.
    ///
    /// # Panics
    /// Fails if the final endpoint of a two-sample line is missing.
    #[test]
    fn two_sample_graph_draws_its_latest_endpoint() {
        let flat = graph_frame(&[0.0, 0.0], 2, 0, 2);
        let rising = graph_frame(&[0.0, 100.0], 2, 0, 2);
        assert!(flat.0 != rising.0, "second sample must affect graph pixels");
    }

    /// The newest ring element affects pixels after wrapping from start 17 to physical index 16.
    ///
    /// # Panics
    /// Fails when changing the newest sample leaves a wrapped graph unchanged.
    #[test]
    fn newest_wrapped_graph_sample_changes_the_pixels() {
        let steady = [0.0_f32; 60];
        let mut impulse = steady;
        impulse[16] = 100.0; // start 17, count 60: final sample wraps to 16.
        assert!(
            graph_frame(&steady, 60, 17, 60).0 != graph_frame(&impulse, 60, 17, 60).0,
            "newest wrapped sample must affect graph pixels"
        );
    }

    /// Zero/oversized capacities, excessive count and out-of-range starts draw no graph pixels.
    ///
    /// # Panics
    /// Fails if any malformed ring produces visible pixels.
    #[test]
    fn malformed_graph_ring_metadata_draws_nothing() {
        let samples = [25.0_f32; 60];
        for (size, start, count) in [(0, 0, 2), (61, 0, 2), (60, 0, 61), (60, 60, 2), (60, usize::MAX, 2)] {
            let frame = graph_frame(&samples, size, start, count);
            assert!(frame.0.iter().all(|byte| *byte == 0), "{size}, {start}, {count}");
        }
    }

    /// An isolated spike at every logical history offset survives three ring rotations.
    ///
    /// # Errors
    /// Returns an invalid ring index or a missing graph endpoint or spike.
    #[test]
    fn every_graph_sample_can_show_an_isolated_spike_after_ring_wrap() -> Result<(), String> {
        for start in [0_usize, 17, 59] {
            let flat = [0.0; 60];
            let reference = graph_frame(&flat, 60, start, 60);
            for offset in 0..60 {
                let mut samples = flat;
                *samples.get_mut((start + offset).checked_rem(60).checked()?).checked()? = 100.0;
                check!(
                    graph_frame(&samples, 60, start, 60).0 != reference.0,
                    "lost spike at offset {offset}, ring start {start}"
                );
            }
        }
        Ok(())
    }

    /// A lone sample remains visible at the graph's newest right edge.
    ///
    /// # Panics
    /// Fails if a lone sample is missing from the newest graph position.
    #[test]
    fn single_graph_sample_is_visible_at_the_newest_edge() {
        let frame = graph_frame(&[100.0], 1, 0, 1);
        assert_eq!(frame.pixel(61, 2), Rgb565::WHITE.into_storage());
    }

    /// A constant range draws the horizontal history at the graph's center row.
    ///
    /// # Panics
    /// Fails if the constant series leaves the expected centered row.
    #[test]
    fn constant_graph_uses_the_middle_row() {
        let mut frame = AlignedFrame::boxed();
        primitives::draw_mini_graph(
            &mut St7789Renderer::new(&mut frame.0),
            Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
            primitives::GraphRing {
                buffer: &[5.0; 60],
                capacity: 60,
                start: 0,
                count: 60,
            },
            (5.0, 5.0),
            |_| Rgb565::WHITE,
        );
        for x in 2..62 {
            assert_eq!(frame.pixel(x, 9), Rgb565::WHITE.into_storage());
        }
    }

    /// Nonfinite/inverted/overflowing scales and unrepresentable coordinates/sizes draw nothing.
    ///
    /// # Panics
    /// Fails if an invalid scale or unrepresentable rectangle draws pixels.
    #[test]
    fn graph_rejects_invalid_scales_and_unrepresentable_geometry() {
        for (x, y, w, height, min, max) in [
            (0_i32, 0_i32, 64, 20, f32::NAN, 100.0),
            (0_i32, 0_i32, 64, 20, 0.0, f32::INFINITY),
            (0_i32, 0_i32, 64, 20, 100.0, 0.0),
            (0_i32, 0_i32, 64, 20, -f32::MAX, f32::MAX),
            (i32::MAX, 0_i32, 64, 20, 0.0, 100.0),
            (0_i32, i32::MAX, 64, 20, 0.0, 100.0),
            (0_i32, 0_i32, u32::MAX, 20, 0.0, 100.0),
            (0_i32, 0_i32, i32::MAX.cast_unsigned(), 20, 0.0, 100.0),
        ] {
            let mut frame = AlignedFrame::boxed();
            primitives::draw_mini_graph(
                &mut St7789Renderer::new(&mut frame.0),
                Rectangle::new(Point::new(x, y), Size::new(w, height)),
                primitives::GraphRing {
                    buffer: &[0.0, 100.0],
                    capacity: 2,
                    start: 0,
                    count: 2,
                },
                (min, max),
                |_| Rgb565::WHITE,
            );
            assert!(frame.0.iter().all(|byte| *byte == 0));
        }
    }

    /// A NaN middle sample leaves a true gap between valid endpoints without interpolation or fabricated points.
    ///
    /// # Panics
    /// Fails if a missing observation is connected across a gap.
    #[test]
    fn nonfinite_graph_sample_breaks_the_line_without_fabricating_a_point() {
        let frame = graph_frame(&[0.0, f32::NAN, 100.0], 3, 0, 3);
        assert_eq!(frame.pixel(2, 17), Rgb565::WHITE.into_storage());
        assert_eq!(frame.pixel(61, 2), Rgb565::WHITE.into_storage());
        for x in 3..61 {
            for y in 2..18 {
                assert_eq!(frame.pixel(x, y), 0);
            }
        }
    }

    /// A narrow finite voltage range still maps its endpoints across the full available graph height.
    ///
    /// # Panics
    /// Fails if the narrow-range series does not span the expected vertical extent.
    #[test]
    fn small_finite_graph_range_still_uses_the_full_height() {
        let mut frame = AlignedFrame::boxed();
        primitives::draw_mini_graph(
            &mut St7789Renderer::new(&mut frame.0),
            Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
            primitives::GraphRing {
                buffer: &[12.0, 12.05],
                capacity: 2,
                start: 0,
                count: 2,
            },
            (12.0, 12.05),
            |_| Rgb565::WHITE,
        );
        assert_eq!(frame.pixel(2, 17), Rgb565::WHITE.into_storage());
        assert_eq!(frame.pixel(61, 2), Rgb565::WHITE.into_storage());
    }
}
