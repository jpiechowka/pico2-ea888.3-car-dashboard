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
#![deny(unsafe_code)]
//! Native shared-renderer frames and repeatable host timing samples.
//! Run with an output directory; convert PPM files losslessly to PNG.
//! Optional `--animation` adds forty 50ms samples per two-second cycle beneath
//! `animation/`, named theme-Geometry-0000.ppm through theme-Geometry-1950.ppm.
//! Run `cargo run --release --example startup_gallery -- output --animation`.
use core::error::Error;
use core::fmt::Write as _;
use core::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;
use std::{env, fs, io};

use dashboard_config::Geometry;
use dashboard_core::display::St7789Renderer;
use dashboard_core::startup::{Phase, StartupFacts, StartupProfile, StartupTheme, draw};
use dashboard_core::vehicle_status::VehicleStatus;
use dashboard_host_validation::AlignedFrame;

/// Writes procedural-theme/geometry PPM samples and 30 host timing samples per case to the CLI directory.
///
/// Optional `--animation` adds 40 frames per cycle. Timings cover host rendering only.
///
/// # Errors
/// Returns argument, unexpected theme, timing or I/O errors. Existing files are replaced
/// and errors may leave partial output.
fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let directory = PathBuf::from(args.next().ok_or("expected output directory")?);
    let animation = match args.next() {
        None => false,
        Some(flag) if flag == "--animation" => true,
        Some(_) => return Err("expected --animation after directory".into()),
    };
    if args.next().is_some() {
        return Err("unexpected trailing argument".into());
    }
    if animation {
        fs::create_dir_all(directory.join("animation"))?;
    }
    fs::create_dir_all(&directory)?;
    let facts = StartupFacts {
        vehicle: VehicleStatus::Demo,
        config_ok: true,
        settings_loaded: true,
        configured_sources: 8,
    };
    let mut samples = String::from("theme,geometry,sample,ns_per_frame\n");
    for geometry in [Geometry::Landscape, Geometry::Portrait] {
        let shape = match geometry {
            Geometry::Portrait => "Portrait",
            Geometry::Landscape => "Landscape",
        };
        for theme in StartupTheme::ALL {
            let name = theme_name(theme)?;
            let profile = StartupProfile {
                theme,
                ..StartupProfile::DEFAULT
            };
            let mut frame = AlignedFrame::boxed();
            for time in [0, 350, 1200, 1999] {
                draw(
                    &mut St7789Renderer::with_geometry(&mut frame.0, geometry),
                    Phase::Splash,
                    profile,
                    time,
                    false,
                    facts,
                );
                write_frame(directory.join(format!("{name}-{shape}-{time}.ppm")), geometry, &frame)?;
            }
            if animation {
                for time in (0..2000).step_by(50) {
                    draw(
                        &mut St7789Renderer::with_geometry(&mut frame.0, geometry),
                        Phase::Splash,
                        profile,
                        time,
                        false,
                        facts,
                    );
                    write_frame(
                        directory
                            .join("animation")
                            .join(format!("{name}-{shape}-{time:04}.ppm")),
                        geometry,
                        &frame,
                    )?;
                }
            }
            let mut framebuffer = &mut frame.0;
            for sample in 0_u8..30 {
                let start = Instant::now();
                for time in (0..2000).step_by(20) {
                    draw(
                        &mut St7789Renderer::with_geometry(black_box(&mut *framebuffer), geometry),
                        Phase::Splash,
                        profile,
                        time,
                        false,
                        facts,
                    );
                    framebuffer = black_box(framebuffer);
                }
                writeln!(
                    samples,
                    "{name},{shape},{sample},{}",
                    start
                        .elapsed()
                        .as_nanos()
                        .checked_div(100)
                        .ok_or("invalid timing batch size")?
                )?;
            }
        }
    }
    fs::write(directory.join("timings.csv"), samples)?;
    Ok(())
}

/// Writes RGB888 P6 pixels from big-endian RGB565 `frame` to `path`, declaring caller-matched `geometry` dimensions.
///
/// # Errors
/// Returns filesystem errors; replaces an existing file and may leave partial bytes on failure.
fn write_frame(
    path: PathBuf,
    geometry: Geometry,
    frame: &AlignedFrame,
) -> io::Result<()> {
    let mut ppm = format!("P6\n{} {}\n255\n", geometry.width(), geometry.height()).into_bytes();
    for pixel in frame.0.as_chunks::<2>().0 {
        ppm.extend_from_slice(&dashboard_config::Color(u16::from_be_bytes(*pixel)).rgb888());
    }
    fs::write(path, ppm)
}

/// Return the file and CSV identifier for procedural `theme`.
///
/// # Errors
/// Returns an error for custom artwork, which has no procedural renderer.
fn theme_name(theme: StartupTheme) -> Result<&'static str, Box<dyn Error>> {
    Ok(match theme {
        StartupTheme::Aezakmi => "aezakmi",
        StartupTheme::Turbo => "turbo",
        StartupTheme::Sanic => "sanic",
        StartupTheme::BoostBro => "boost-bro",
        StartupTheme::WhereLambo => "where-lambo",
        StartupTheme::MachineSpirit => "machine-spirit",
        StartupTheme::RitualDiagnostics => "ritual-diagnostics",
        StartupTheme::RedGoesFasta => "red-goes-fasta",
        StartupTheme::BoostPadawan => "boost-padawan",
        StartupTheme::TurboBrainlet => "turbo-brainlet",
        StartupTheme::Custom => return Err("unexpected artwork in procedural list".into()),
    })
}
