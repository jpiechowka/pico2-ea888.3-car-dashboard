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
//! Legacy cell mapping and opaque-overlay restoration through the shared scene.
#[cfg(test)]
mod tests {
    //! Legacy cell mapping and opaque-overlay restoration through the shared scene.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::dashboard::{DashboardScene, Overlay};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::SensorId;
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::{AlignedFrame, colors};

    /// Every overlay changes pixels; removing it restores a fresh frame and the fixed eight-channel cell order.
    ///
    /// # Panics
    /// Panics if an overlay fails to alter or restore pixels or the sensor order changes.
    #[test]
    fn scene_cell_order_and_overlay_removal_match_a_fresh_frame() {
        let mut model = AcquisitionModel::demo();
        assert!(model.ingest_batch([1.2, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        let snapshot = model.snapshot();
        let mut scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 40.0,
            fps_average: 39.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut frame = AlignedFrame::boxed();
        let mut reference = AlignedFrame::boxed();
        scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
        for overlay in [
            Overlay::Reset,
            Overlay::Fps(FpsMode::Combined),
            Overlay::BoostUnit(true),
            Overlay::Brightness(Brightness::Percent(0)),
            Overlay::Critical(SensorId::Egt, true),
        ] {
            scene.overlay = Some(overlay);
            scene.draw_full(&mut St7789Renderer::new(&mut frame.0));
            assert!(frame.0.iter().ne(reference.0.iter()), "overlay must change the raster");
            scene.overlay = None;
            scene.draw_full(&mut St7789Renderer::new(&mut frame.0));
            assert!(
                frame.0.iter().eq(reference.0.iter()),
                "removing the overlay must restore every pixel"
            );
        }
        assert_eq!(scene.cell_sensor(0), Some(0));
        assert_eq!(scene.cell_sensor(1), Some(7));
        assert_eq!(scene.cell_sensor(2), Some(6));
        assert_eq!(scene.cell_sensor(3), Some(2));
        assert_eq!(scene.cell_sensor(4), Some(1));
        assert_eq!(scene.cell_sensor(5), Some(3));
        assert_eq!(scene.cell_sensor(6), Some(4));
        assert_eq!(scene.cell_sensor(7), Some(5));
        assert_eq!(scene.cell_sensor(8), None);
    }
}
