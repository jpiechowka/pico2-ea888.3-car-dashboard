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
//! Legacy FPS formatting and two-buffer header repair checked against fresh pixels.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Legacy FPS formatting and two-buffer header repair checked against fresh pixels.
    use dashboard_host_validation::render::{FpsMode, RenderState};
    use dashboard_host_validation::renderer::St7789Renderer;
    use dashboard_host_validation::{AlignedFrame, widgets};

    use super::checks::{Checked as _, check, check_eq};

    /// Checks ties-to-even integer FPS formatting, disabled output and explicit nonfinite/out-of-range markers.
    ///
    /// # Errors
    /// Returns an error for a rounding mismatch or missing invalid-rate marker.
    #[test]
    fn fps_text_has_bounded_output_and_explicit_invalid_values() -> Result<(), String> {
        use dashboard_host_validation::render::format_fps;
        for (value, expected) in [
            (40.5, "40 FPS"),
            (40.6, "41 FPS"),
            (41.5, "42 FPS"),
            (-0.0, "0 FPS"),
            (-1.0, "-- FPS"),
            (f32::NAN, "-- FPS"),
            (f32::INFINITY, "-- FPS"),
            (f32::MAX, "-- FPS"),
        ] {
            check_eq!(format_fps(FpsMode::Instant, value, 0.0).as_str(), expected);
        }
        check_eq!(format_fps(FpsMode::Combined, 9999.0, 9999.0).as_str(), "9999/9999 AVG");
        check_eq!(
            format_fps(FpsMode::Combined, f32::NAN, f32::NEG_INFINITY).as_str(),
            "--/-- AVG"
        );
        check!(format_fps(FpsMode::Off, f32::MAX, f32::MAX).is_empty());
        Ok(())
    }

    /// Page clears invalidate both physical headers even when their formatted FPS values remain unchanged.
    ///
    /// # Errors
    /// Returns an error for cached header pixels surviving the page transition.
    #[test]
    fn page_transition_clears_each_buffer_before_returning_to_cached_header() -> Result<(), String> {
        let mut state = RenderState::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        widgets::draw_header(
            &mut St7789Renderer::new(&mut reference.0),
            FpsMode::Combined,
            40.0,
            39.0,
        );
        for buffer in [0, 1, 0, 1, 0] {
            // main clears both alternating buffers on a page transition.
            frames.get_mut(buffer).checked()?.0.fill(0);
            state.mark_display_cleared();
            check!(state.check_header_dirty(buffer, FpsMode::Combined, 40.0, 39.0));
            widgets::draw_header(
                &mut St7789Renderer::new(&mut frames.get_mut(buffer).checked()?.0),
                FpsMode::Combined,
                40.0,
                39.0,
            );
            state.end_frame();
            check!(
                frames.get_mut(buffer).checked()?.0.get(..320 * 26 * 2).checked()?
                    == reference.0.get(..320 * 26 * 2).checked()?
            );
        }
        Ok(())
    }

    /// Alternating buffers converge to fresh headers across rounding boundaries and every FPS display mode.
    ///
    /// # Errors
    /// Returns an error for FPS digits or mode text left stale in either buffer.
    #[test]
    fn header_pixels_converge_after_rounding_boundaries_and_mode_changes() -> Result<(), String> {
        let mut state = RenderState::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for mode in [FpsMode::Instant, FpsMode::Average, FpsMode::Combined, FpsMode::Off] {
            for value in [40.0, 40.5, 40.6, 41.0, 41.5, 41.6] {
                let mut reference = AlignedFrame::boxed();
                widgets::draw_header(&mut St7789Renderer::new(&mut reference.0), mode, value, value);
                for buffer in [0, 1, 0, 1] {
                    if state.check_header_dirty(buffer, mode, value, value) {
                        widgets::draw_header(
                            &mut St7789Renderer::new(&mut frames.get_mut(buffer).checked()?.0),
                            mode,
                            value,
                            value,
                        );
                    }
                    state.end_frame();
                    check!(
                        frames.get_mut(buffer).checked()?.0.get(..320 * 26 * 2).checked()?
                            == reference.0.get(..320 * 26 * 2).checked()?,
                        "header pixels: {mode:?}, {value}, buffer {buffer}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Removing an opaque popup repairs corrupted header bytes in both buffers without requiring new telemetry.
    ///
    /// # Errors
    /// Returns an error for header damage left after popup removal.
    #[test]
    fn popup_removal_repairs_both_header_buffers_without_a_value_change() -> Result<(), String> {
        let mut state = RenderState::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for buffer in [0, 1] {
            check!(state.check_header_dirty(buffer, FpsMode::Off, 0.0, 0.0));
            widgets::draw_header(
                &mut St7789Renderer::new(&mut frames.get_mut(buffer).checked()?.0),
                FpsMode::Off,
                0.0,
                0.0,
            );
            state.end_frame();
        }
        let expected = frames[0].0.to_vec();
        state.update_popup(Some(1));
        for frame in &mut frames {
            frame.0.get_mut(100..110).checked()?.fill(0);
        }
        state.update_popup(None);
        for buffer in [0, 1, 0, 1] {
            if state.check_header_dirty(buffer, FpsMode::Off, 0.0, 0.0) {
                widgets::draw_header(
                    &mut St7789Renderer::new(&mut frames.get_mut(buffer).checked()?.0),
                    FpsMode::Off,
                    0.0,
                    0.0,
                );
            }
            state.end_frame();
            check!(
                frames.get_mut(buffer).checked()?.0.get(..320 * 26 * 2).checked()?
                    == expected.get(..320 * 26 * 2).checked()?,
                "buffer {buffer}"
            );
        }
        Ok(())
    }
}
