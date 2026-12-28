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
//! Equivalent-gasoline AFR formatting, qualification and retained-cell pixel repair.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Equivalent-gasoline AFR formatting, qualification and retained-cell pixel repair.
    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::{Quality, SensorId, Source};
    use dashboard_host_validation::styles::{CENTERED, LABEL_STYLE_WHITE};
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::widgets::cell_text;
    use dashboard_host_validation::{AlignedFrame, colors};
    use embedded_graphics::prelude::*;
    use embedded_graphics::text::Text;

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Returns a raw legacy scene borrowing `snapshot` and evaluating freshness at
    /// monotonic milliseconds `now_ms`, with no overlays or FPS text.
    fn scene(
        snapshot: &DashboardSnapshot,
        now_ms: u64,
    ) -> DashboardScene<'_> {
        DashboardScene {
            readings: None,
            layout: None,
            measurements: snapshot,
            status: VehicleStatus::Demo,
            now_ms,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        }
    }

    /// Returns canonical demo channels with only dimensionless `lambda` varied.
    fn values(lambda: f32) -> [f32; 8] { [1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, lambda] }

    /// Returns packed pixels from `frame` for lambda interior x=81..158 and rows
    /// from `top` inclusive to `bottom` exclusive; callers supply ordered landscape bounds within 0..=240.
    fn row(
        frame: &AlignedFrame,
        top: usize,
        bottom: usize,
    ) -> Vec<u16> {
        (top..bottom)
            .flat_map(|y| (81..159).map(move |x| frame.pixel(x, y)))
            .collect()
    }

    /// AFR uses unrounded lambda and remains explicitly labelled with its 14.7 equivalent-gasoline assumption.
    ///
    /// # Errors
    /// Returns an error for an incorrect stoichiometric multiplier or prematurely rounded lambda.
    #[test]
    fn afr_is_derived_from_unrounded_lambda_on_the_labelled_gasoline_scale() -> Result<(), String> {
        for (lambda, expected_lambda, expected_afr) in [
            (0.8, "0.800", "AFR 11.76"),
            (1.0, "1.000", "AFR 14.70"),
            (1.2, "1.200", "AFR 17.64"),
            (0.8002, "0.800", "AFR 11.76"),
            (0.8004, "0.800", "AFR 11.77"),
        ] {
            let text = cell_text::lambda(lambda);
            check_eq!(text.0[0], expected_lambda);
            check_eq!(text.0[1], expected_afr);
            check_eq!(text.0[2], "EQ 14.7");
        }
        Ok(())
    }

    /// Nonfinite, nonpositive and unrepresentable lambda-derived AFR display `AFR --`, never numeric evidence.
    ///
    /// # Errors
    /// Returns an error for a numeric AFR derived from an invalid or unrepresentable sample.
    #[test]
    fn invalid_or_unrepresentable_lambda_never_produces_a_numeric_afr() -> Result<(), String> {
        for lambda in [
            0.0,
            -0.0,
            -1.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            f32::MIN_POSITIVE,
            100.0,
        ] {
            let text = cell_text::lambda(lambda);
            check_eq!(text.0[1], "AFR --", "lambda={lambda}");
        }
        Ok(())
    }

    /// Independent glyph baselines verify AFR/assumption text inside the lambda cell and untouched neighboring pixels.
    ///
    /// # Errors
    /// Returns an error for a missing or misplaced AFR or scale label.
    #[test]
    fn afr_and_scale_are_rasterized_inside_the_lambda_cell() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch(values(0.8), 0));
        let snapshot = model.snapshot();
        let mut actual = AlignedFrame::boxed();
        actual.0.fill(0x5A);
        scene(&snapshot, 0).draw_cell(&mut St7789Renderer::new(&mut actual.0), 1);
        let mut expected = AlignedFrame::boxed();
        let mut renderer = St7789Renderer::new(&mut expected.0);
        for (text, baseline) in [("AFR 11.76", 84_i32), ("EQ 14.7", 125_i32)] {
            check_eq!(
                Text::with_text_style(text, Point::new(120, baseline), LABEL_STYLE_WHITE, CENTERED,)
                    .draw(&mut renderer)
                    .map(|cursor| cursor.y),
                Ok(baseline)
            );
        }
        check_eq!(row(&actual, 73, 91), row(&expected, 73, 91));
        check_eq!(row(&actual, 115, 132), row(&expected, 115, 132));
        check!(row(&actual, 73, 91).iter().any(|pixel| *pixel != 0));
        for y in 0..240 {
            for x in 0..320 {
                if !(81..159).contains(&x) || !(27..132).contains(&y) {
                    check_eq!(actual.pixel(x, y), 0x5A5A, "neighbor {x},{y}");
                }
            }
        }
        Ok(())
    }

    /// A change hidden by primary lambda precision still repairs both buffers when the derived AFR digits change.
    ///
    /// # Errors
    /// Returns an error for old AFR digits after a rounding transition.
    #[test]
    fn afr_only_rounding_change_redraws_both_retained_buffers() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch(values(0.8002), 0));
        let first = model.snapshot();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for (buffer, frame) in frames.iter_mut().enumerate() {
            check!(
                cache
                    .draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene(&first, 0))
                    .clear
            );
        }
        let old_afr = row(&frames[0], 73, 91);
        check!(model.ingest_batch(values(0.8004), 1));
        let changed = model.snapshot();
        let mut reference = AlignedFrame::boxed();
        scene(&changed, 1).draw_full(&mut St7789Renderer::new(&mut reference.0));
        for (buffer, frame) in frames.iter_mut().enumerate() {
            let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene(&changed, 1));
            check_eq!(
                redraw.cells,
                1 << 1_i32,
                "AFR must dirty its cell despite unchanged lambda digits"
            );
            check!(frame.0 == reference.0);
            check!(row(frame, 73, 91) != old_afr);
            check_eq!(cache.prepare(buffer, &scene(&changed, 1)).cells, 0);
        }
        Ok(())
    }

    /// Stale, invalid, future and wrong-source samples remove previously visible AFR in both retained buffers.
    ///
    /// # Errors
    /// Returns an error for a visible AFR after loss of sample qualification.
    #[test]
    fn afr_disappears_with_stale_invalid_faulted_or_unqualified_lambda() -> Result<(), String> {
        let lambda_index = SensorId::ALL
            .into_iter()
            .position(|sensor| sensor == SensorId::Lambda)
            .checked()?;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch(values(0.8), 0));
        let fresh = model.snapshot();
        let mut cases = Vec::new();
        for quality in [
            Quality::Unknown,
            Quality::Unsupported,
            Quality::TransportError,
            Quality::InvalidPayload,
        ] {
            let mut snapshot = fresh;
            snapshot.metadata_mut().get_mut(lambda_index).checked()?.quality = quality;
            cases.push((snapshot, 0));
        }
        cases.push((fresh, 501));
        let mut wrong_source = fresh;
        wrong_source.metadata_mut().get_mut(lambda_index).checked()?.source = Source::Unknown;
        cases.push((wrong_source, 0));
        let mut future = fresh;
        future.metadata_mut().get_mut(lambda_index).checked()?.received_at_ms = Some(1);
        cases.push((future, 0));
        for (snapshot, now_ms) in cases {
            let mut cache = DashboardCache::new();
            let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            let mut reference = AlignedFrame::boxed();
            scene(&snapshot, now_ms).draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let valid_scene = scene(&fresh, 500);
                let live_redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &valid_scene);
                redraw::check(live_redraw, &valid_scene);
                let live_afr = row(frame, 73, 91);
                let redraw = cache.draw(
                    &mut St7789Renderer::new(&mut frame.0),
                    buffer,
                    &scene(&snapshot, now_ms),
                );
                check!(redraw.cells & (1 << 1_i32) != 0);
                check!(frame.0 == reference.0);
                check!(row(frame, 73, 91) != live_afr);
            }
        }
        Ok(())
    }
}
