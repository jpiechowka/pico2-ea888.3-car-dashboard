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
//! Export shared RGB565 scene samples for visual inspection, without image crates.
use std::env::args_os;
use std::fs::{create_dir_all, write};
use std::io::{Error, ErrorKind};
use std::path::PathBuf;

use dashboard_core::display::{FrameBuffer, St7789Renderer};
use dashboard_core::startup::{Phase, StartupFacts, StartupProfile, StartupTheme, draw};
use dashboard_core::vehicle_status::VehicleStatus;
/// Writes four landscape RGB565 samples for each procedural theme into the first
/// CLI argument's directory, creating it if necessary and replacing matching files.
///
/// # Errors
/// Returns invalid input for a missing or empty directory and propagates
/// directory or frame write failures. Earlier frame files may remain.
fn main() -> Result<(), Error> {
    let directory = args_os()
        .nth(1)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "expected output directory"))?;
    create_dir_all(&directory)?;
    let mut frame = Box::new(FrameBuffer::new());
    for (index, theme) in StartupTheme::ALL.into_iter().enumerate() {
        for (sample, time) in [0, 350, 1200, 1999].into_iter().enumerate() {
            draw(
                &mut St7789Renderer::new(&mut frame),
                Phase::Splash,
                StartupProfile {
                    theme,
                    ..StartupProfile::DEFAULT
                },
                time,
                false,
                StartupFacts {
                    vehicle: VehicleStatus::Demo,
                    config_ok: true,
                    settings_loaded: false,
                    configured_sources: 0,
                },
            );
            write(directory.join(format!("{index}-{sample}.rgb565")), frame.as_slice())?;
        }
    }
    Ok(())
}
