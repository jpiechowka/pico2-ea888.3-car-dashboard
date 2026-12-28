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
//! Exercise the published executable, including its fail-before-output contract.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Exercise the published executable, including its fail-before-output contract.
    use std::path::PathBuf;
    use std::process::{self, Command};
    use std::sync::OnceLock;
    use std::{env, fs};

    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::configured_scene::Layout;
    use dashboard_host_validation::dashboard::DashboardScene;
    use dashboard_host_validation::demo::values;
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::presentation::PresentationState;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::{AlignedFrame, colors};

    use super::checks::{Checked as _, check, check_eq};

    /// Builds the `configured_preview` example once with matching outline features and returns its cached executable
    /// path.
    ///
    /// Honors `CARGO_TARGET_DIR` relative to the host manifest; the first build outcome is cached.
    ///
    /// # Errors
    /// Returns the launch error or unsuccessful exit status.
    fn executable() -> Result<&'static PathBuf, String> {
        /// Process-wide successful example path shared by concurrently running tests.
        static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
        EXE.get_or_init(|| {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let status = Command::new(env!("CARGO"))
                .current_dir(&root)
                .args(["build", "--locked", "--example", "configured_preview"])
                .args((!cfg!(feature = "simple-outline")).then_some("--no-default-features"))
                .status()
                .checked()?;
            check!(status.success(), "build failed: {status}");
            let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |path| root.join(path));
            Ok(target
                .join("debug/examples")
                .join(format!("configured_preview{}", env::consts::EXE_SUFFIX)))
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    /// Returns binary P6 bytes for RGB565 `frame` with header dimensions from `geometry`.
    /// Expands 5/6-bit channels by bit replication; caller must supply the frame's actual geometry.
    fn ppm(
        frame: &AlignedFrame,
        geometry: Geometry,
    ) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", geometry.width(), geometry.height()).into_bytes();
        for pixel in frame.0.as_chunks::<2>().0 {
            let [high, low] = *pixel;
            let (red, green, blue) = (high >> 3_u8, ((high & 7) << 3_u8) | (low >> 5_u8), low & 31);
            out.extend_from_slice(&[
                (red << 3_i32) | (red >> 2_i32),
                (green << 2_i32) | (green >> 4_i32),
                (blue << 3_i32) | (blue >> 2_i32),
            ]);
        }
        out
    }

    /// Executable output matches configured smoothing/peaks; invalid view selection preserves existing output bytes.
    ///
    /// Creates and removes process-specific temporary fixtures; an early failure may leave these files for diagnosis.
    ///
    /// # Errors
    /// Returns the first example build, file operation or pixel comparison failure.
    #[test]
    fn published_snapshot_uses_bound_advanced_acquisition_and_prepared_readings() -> Result<(), String> {
        let dir = env::temp_dir().join(format!("dashboard-preview-{}", process::id()));
        fs::create_dir_all(&dir).checked()?;
        let selected = dir.join("advanced.eav");
        let output = dir.join("snapshot.ppm");
        let mut raw = default_config();
        raw.history_seconds = [30; 8];
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        raw.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Maximum;
        raw.widgets.first_mut().checked()?.advanced.peak_hold_ms = 60000;
        raw.widgets.first_mut().checked()?.warning.trigger = 0.2;
        raw.widgets.first_mut().checked()?.warning.clear = 0.1;
        raw.widgets.first_mut().checked()?.warning.on_ms = 100;
        let config = validate(raw).checked()?;
        let mut bytes = [0; MAX_FILE_BYTES];
        fs::write(&selected, encode(&config, &mut bytes).checked()?).checked()?;
        let result = Command::new(executable()?)
            .args([&output, &selected])
            .output()
            .checked()?;
        check!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let mut model = AcquisitionModel::demo_configured(&config);
        let mut presentation = PresentationState::new();
        for n in 0..60 {
            let now = n * 2000;
            check!(model.ingest_batch(values(now), now));
            check!(
                presentation
                    .prepare(&config, &model.snapshot(), config.config().boot_view, now, false)
                    .widget(0)
                    .is_some()
            );
        }
        let snapshot = model.snapshot();
        let readings = presentation.prepare(&config, &snapshot, config.config().boot_view, 118_000, false);
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Layout::new(&config, config.config().boot_view, false),
            measurements: &snapshot,
            now_ms: 118_000,
            status: VehicleStatus::Demo,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Combined,
            fps_instant: 70.0,
            fps_average: 69.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut frame = AlignedFrame::boxed();
        scene.draw_full(&mut St7789Renderer::new(&mut frame.0));
        check!(
            fs::read(&output).checked()? == ppm(&frame, Geometry::Landscape),
            "published snapshot diverges from configured prepared shared renderer"
        );
        // Reject an unknown view before opening even an already-existing destination.
        fs::write(&output, b"preserve existing output").checked()?;
        let rejected = Command::new(executable()?)
            .arg(&output)
            .arg(&selected)
            .arg("255")
            .output()
            .checked()?;
        check!(!rejected.status.success());
        check_eq!(fs::read(&output).checked()?, b"preserve existing output");
        fs::remove_file(&selected).checked()?;
        fs::remove_file(&output).checked()?;
        fs::remove_dir(&dir).checked()?;
        Ok(())
    }

    /// Device defaults and explicit view overrides produce exact shared-renderer geometry and PPM pixels.
    ///
    /// Creates and removes process-specific temporary fixtures; an early failure may leave these files for diagnosis.
    ///
    /// # Errors
    /// Returns the first example build, file operation or pixel comparison failure.
    #[test]
    fn published_snapshot_resolves_selected_view_geometry() -> Result<(), String> {
        let dir = env::temp_dir().join(format!("dashboard-preview-geometry-{}", process::id()));
        fs::create_dir_all(&dir).checked()?;
        let selected = dir.join("geometry.eav");
        let output = dir.join("snapshot.ppm");
        for (device, override_orientation, geometry) in [
            (Orientation::Portrait, None, Geometry::Portrait),
            (Orientation::Landscape, Some(Orientation::Portrait), Geometry::Portrait),
            (Orientation::Portrait, Some(Orientation::Landscape), Geometry::Landscape),
        ] {
            let mut raw = default_config();
            raw.orientation = device;
            raw.views.first_mut().checked()?.id = 2;
            raw.views.first_mut().checked()?.orientation = override_orientation;
            raw.views
                .push(View {
                    id: 1,
                    name: "Boot".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for (index, widget) in raw.widgets.iter_mut().enumerate() {
                widget.view = 2;
                widget.placement.column = u8::try_from(index)
                    .checked()?
                    .checked_rem(geometry.columns())
                    .checked()?;
                widget.placement.row = u8::try_from(index)
                    .checked()?
                    .checked_div(geometry.columns())
                    .checked()?;
            }
            let config = validate(raw).checked()?;
            let mut bytes = [0; MAX_FILE_BYTES];
            fs::write(&selected, encode(&config, &mut bytes).checked()?).checked()?;
            let result = Command::new(executable()?)
                .args([&output, &selected])
                .arg("2")
                .output()
                .checked()?;
            check!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            let actual = fs::read(&output).checked()?;
            let header = format!("P6\n{} {}\n255\n", geometry.width(), geometry.height());
            check!(
                actual.starts_with(header.as_bytes()),
                "wrong geometry: {device:?}/{override_orientation:?}"
            );
            check_eq!(actual.len(), header.len() + 320 * 240 * 3);
            let mut model = AcquisitionModel::demo_configured(&config);
            let mut presentation = PresentationState::new();
            for n in 0..60 {
                let now = n * 2000;
                check!(model.ingest_batch(values(now), now));
                check!(
                    presentation
                        .prepare(&config, &model.snapshot(), 2, now, false)
                        .widget(0)
                        .is_some()
                );
            }
            let snapshot = model.snapshot();
            let readings = presentation.prepare(&config, &snapshot, 2, 118_000, false);
            let scene = DashboardScene {
                readings: Some(&readings),
                layout: Layout::new(&config, 2, false),
                measurements: &snapshot,
                now_ms: 118_000,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Combined,
                fps_instant: 70.0,
                fps_average: 69.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            let mut frame = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, geometry));
            check!(
                actual == ppm(&frame, geometry),
                "native geometry pixels differ: {device:?}/{override_orientation:?}"
            );
        }
        fs::remove_file(selected).checked()?;
        fs::remove_file(output).checked()?;
        fs::remove_dir(dir).checked()?;
        Ok(())
    }
}
