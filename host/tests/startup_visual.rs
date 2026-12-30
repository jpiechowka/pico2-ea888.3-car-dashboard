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

    /// Stored legacy IDs share the active default art without falling into the custom-asset error path.
    ///
    /// # Errors
    /// Return a missing ID or the first different pixel buffer.
    #[test]
    fn retired_selections_follow_the_default_scene() -> Result<(), String> {
        for geometry in Geometry::ALL {
            for time in [0_u64, 350, 1200, 1999, u64::MAX] {
                let default = render(StartupTheme::Aezakmi, geometry, time, true, false);
                for tag in [4_u8, 6, 7, 8, 9] {
                    let theme = StartupTheme::from_wire_tag(tag).checked()?;
                    check!(
                        render(theme, geometry, time, true, false).0 == default.0,
                        "tag {tag}, {geometry:?} at {time}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Return the native bands where `theme` expects ink and the rows reserved for white
    /// space in `geometry`. The two taller scenes replace the caption with a road or dial.
    const fn bands(
        theme: StartupTheme,
        geometry: Geometry,
    ) -> (&'static [(usize, usize)], &'static [usize]) {
        match (theme, geometry) {
            (StartupTheme::Sanic, Geometry::Landscape) => {
                (&[(10, 48), (57, 190), (202, 205), (208, 211)], &[52, 206, 215])
            }
            (StartupTheme::Sanic, Geometry::Portrait) => {
                (&[(23, 68), (89, 218), (234, 237), (240, 243)], &[72, 238, 265])
            }
            (StartupTheme::BoostBro, Geometry::Landscape) => {
                (
                    &[(7, 22), (27, 58), (64, 87), (99, 108), (204, 214)],
                    &[24, 60, 93, 215],
                )
            }
            (StartupTheme::BoostBro, Geometry::Portrait) => {
                (
                    &[(14, 29), (37, 82), (88, 111), (126, 135), (257, 267)],
                    &[33, 84, 118, 269],
                )
            }
            (_, Geometry::Landscape) => (&[(10, 52), (194, 215)], &[52, 192, 215]),
            (_, Geometry::Portrait) => (&[(23, 72), (235, 265)], &[72, 233, 265]),
        }
    }

    /// Keep each title, subject, caption or road separated from the recovery footer in both layouts.
    ///
    /// # Errors
    /// Return the first missing line, invaded gutter or incorrect reduced-motion still.
    #[test]
    fn native_layout_keeps_titles_and_captions_clear() -> Result<(), String> {
        for geometry in Geometry::ALL {
            let width = usize::from(geometry.width());
            for theme in StartupTheme::ALL {
                let (ink, gaps) = bands(theme, geometry);
                let reference = render(theme, geometry, 1200, true, false);
                check!(reference.0 == render(theme, geometry, u64::MAX, false, true).0);
                for time in (0..2000).step_by(50).chain([1999]) {
                    let frame = render(theme, geometry, time, true, false);
                    let pixels = frame.0.as_chunks::<2>().0;
                    let band = |start: usize, end: usize| pixels.get(start * width..end * width).checked();
                    for &(top, end) in ink {
                        check!(
                            band(top, end)?.iter().any(|pixel| *pixel != [255, 255]),
                            "{theme:?} {geometry:?} missing ink in {top}..{end} at {time}"
                        );
                    }
                    for &row in gaps {
                        check!(
                            band(row, row + 1)?.iter().all(|pixel| *pixel == [255, 255]),
                            "{theme:?} {geometry:?} at {time} entered gutter {row}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// The needle may cross graduations but cannot obscure a numeral, the bar unit or any
    /// part of the three-line question. The sampled sweep includes zero and the overshoot.
    ///
    /// # Errors
    /// Return the first off-scale pixel change or absent motion in a native layout.
    #[test]
    fn boost_sweep_preserves_labels_and_dial() -> Result<(), String> {
        for geometry in Geometry::ALL {
            let width = usize::from(geometry.width());
            let (hub_y, limit, unit) = match geometry {
                Geometry::Landscape => (155_usize, 29_usize, 178_usize),
                Geometry::Portrait => (195_usize, 42_usize, 231_usize),
            };
            let reference = render(StartupTheme::BoostBro, geometry, 0, true, false);
            let pixels = reference.0.as_chunks::<2>().0;
            for time in (0..2000).step_by(25).chain([1999]) {
                let image = render(StartupTheme::BoostBro, geometry, time, true, false);
                let mut changed = false;
                for (idx, (old, new)) in pixels.iter().zip(image.0.as_chunks::<2>().0).enumerate() {
                    if old != new {
                        let dx = idx.rem_euclid(width).abs_diff(width.strict_div(2));
                        let row = idx.strict_div(width);
                        let dy = row.abs_diff(hub_y);
                        check!(
                            dx * dx + dy * dy <= limit * limit && (row < unit || dx > 12),
                            "needle obscures dial at {time} ms in {geometry:?}, offset {idx}"
                        );
                        changed = true;
                    }
                }
                if matches!(time, 450 | 600 | 850 | 1000 | 1200) {
                    check!(changed, "missing needle motion at {time} ms in {geometry:?}");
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
