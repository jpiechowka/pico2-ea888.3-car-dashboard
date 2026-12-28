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
//! Procedural splash pixel invariants across geometry, arbitrary time seeks and reduced motion.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Procedural splash pixel invariants across geometry, arbitrary time seeks and reduced motion.
    use dashboard_config::Geometry;
    use dashboard_core::display::St7789Renderer;
    use dashboard_core::startup::*;
    use dashboard_core::vehicle_status::VehicleStatus;
    use dashboard_host_validation::AlignedFrame;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns shared-renderer splash pixels for `theme`/`geometry` at elapsed `time` milliseconds.
    /// `looping` selects repetition and `reduced` selects still output; facts are synthetic successful Demo startup.
    fn render(
        theme: StartupTheme,
        geometry: Geometry,
        time: u64,
        looping: bool,
        reduced: bool,
    ) -> Box<AlignedFrame> {
        let mut frame = AlignedFrame::boxed();
        draw(
            &mut St7789Renderer::with_geometry(&mut frame.0, geometry),
            Phase::Splash,
            StartupProfile {
                theme,
                loop_animation: looping,
                ..StartupProfile::DEFAULT
            },
            time,
            reduced,
            StartupFacts {
                vehicle: VehicleStatus::Demo,
                config_ok: true,
                settings_loaded: true,
                configured_sources: 8,
            },
        );
        frame
    }

    /// Every procedural theme keeps white side margins, majority paper background and a stable footer at sampled phases
    /// in both geometries.
    ///
    /// # Errors
    /// Returns the first splash rendering mismatch.
    #[test]
    fn light_splashes_preserve_quiet_edges_and_footer_at_sampled_animation_phases() -> Result<(), String> {
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            let width = usize::from(geometry.width());
            let height = usize::from(geometry.height());
            for theme in StartupTheme::ALL {
                let reference = render(theme, geometry, 0, true, false);
                let footer = if geometry == Geometry::Portrait { 270 } else { 217 };
                for time in (0..2000).step_by(37) {
                    let frame = render(theme, geometry, time, true, false);
                    let pixels = frame.0.as_chunks::<2>().0;
                    check!(
                        pixels.iter().filter(|pixel| **pixel == [255, 255]).count()
                            > width.checked_mul(height).checked()?.checked_div(2).checked()?,
                        "{theme:?} {geometry:?} {time}: paper background"
                    );
                    for y in 0..height {
                        check_eq!(
                            *pixels.get(y * width).checked()?,
                            [255, 255],
                            "left edge {theme:?} at {time}"
                        );
                        check_eq!(
                            *pixels.get(y * width + width - 1).checked()?,
                            [255, 255],
                            "right edge {theme:?} at {time}"
                        );
                    }
                    check!(
                        frame.0.get(footer * width * 2..).checked()?
                            == reference.0.get(footer * width * 2..).checked()?,
                        "animated content invaded footer {theme:?} {time}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Arbitrary seeks repeat after two seconds; nonlooping/reduced-motion output stays stable through maximum elapsed
    /// time.
    ///
    /// # Errors
    /// Returns the first splash rendering mismatch.
    #[test]
    fn arbitrary_seek_loop_final_and_reduced_frames_are_time_based() -> Result<(), String> {
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            for theme in StartupTheme::ALL {
                check!(
                    render(theme, geometry, 350, true, false).0 != render(theme, geometry, 1200, true, false).0,
                    "{theme:?}"
                );
                check!(render(theme, geometry, 350, true, false).0 == render(theme, geometry, 2350, true, false).0);
                check!(
                    render(theme, geometry, 1999, false, false).0 == render(theme, geometry, u64::MAX, false, false).0
                );
                check!(render(theme, geometry, 0, true, true).0 == render(theme, geometry, u64::MAX, false, true).0);
            }
        }
        Ok(())
    }
}
