//! Pair native startup stills with the corresponding two-second renderer timelines.
use alloc::collections::BTreeMap;
use std::path::Path;

use dashboard_config::Geometry;
use dashboard_config::startup::StartupTheme;
use dashboard_config_tools::read_bounded;
use serde::Serialize;

use super::animation::{SAMPLE_MS, encode};
use super::{Batch, Image, ROOT, names};
use crate::{event, sha};

/// Exclusive end of a startup animation cycle in milliseconds.
const CYCLE_MS: u16 = 2000;
/// Splash elapsed time for the separate still image in milliseconds.
const STILL_MS: u16 = 1200;
/// Public basenames in manifest order. A deleted or renamed pair cannot silently shrink the gallery.
pub(super) const THEMES: [&str; StartupTheme::ALL.len()] = [
    "aezakmi",
    "boost-bro",
    "boost-padawan",
    "machine-spirit",
    "red-goes-fasta",
    "ritual-diagnostics",
    "sanic",
    "turbo",
    "turbo-brainlet",
    "where-lambo",
];
/// Source files covered by the original gallery manifest, in repository-relative form.
const SOURCES: [&str; 3] = [
    "crates/dashboard-core/src/boot_sequence/scene.rs",
    "crates/dashboard-config/src/startup.rs",
    "host/examples/startup_gallery.rs",
];

/// Exact encoded identities for a theme and native orientation.
#[derive(Serialize)]
struct Capture {
    /// Renderer theme name without an orientation suffix.
    theme: String,
    /// Landscape or portrait logical display layout.
    geometry: Geometry,
    /// Lowercase SHA-256 of the PNG bytes.
    png_sha256: String,
    /// Lowercase SHA-256 of the GIF bytes.
    gif_sha256: String,
}

/// Published encoder, input and output identities for this complete batch.
#[derive(Serialize)]
struct Manifest {
    /// CLI package name and build version.
    encoder: &'static str,
    /// Exact Rust dependency declarations for the two encoders.
    encoder_dependencies: BTreeMap<&'static str, &'static str>,
    /// Time per renderer sample in milliseconds.
    sample_ms: u16,
    /// Length of a complete infinite-loop iteration in milliseconds.
    cycle_ms: u16,
    /// Splash elapsed time of the PNG in milliseconds.
    still_ms: u16,
    /// True only after comparing every decoded RGB pixel and frame interval.
    lossless_rgb_verified: bool,
    /// Line ending used for text hashes, independent of checkout settings.
    source_hash_line_endings: &'static str,
    /// Repository-relative paths and normalized SHA-256 values.
    source_sha256: BTreeMap<&'static str, String>,
    /// Alphabetical theme order, landscape before portrait.
    captures: Vec<Capture>,
}

/// Return the normalized SHA-256 for each renderer source.
///
/// Both orientations retain their PNG and GIF hashes alongside normalized source identities. See
/// [`complete_startup_export`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject missing, non-UTF8 or over-4-MiB sources before publishing any images.
fn source_hashes() -> Result<BTreeMap<&'static str, String>, String> {
    SOURCES
        .into_iter()
        .map(|name| {
            let bytes = read_bounded(&Path::new(ROOT).join(name), 4 * 1024 * 1024)
                .map_err(|error| format!("read gallery source {name}: {error}"))?;
            let text = String::from_utf8(bytes).map_err(|error| format!("gallery source {name}: {error}"))?;
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            Ok((name, sha(normalized.as_bytes())))
        })
        .collect()
}

/// Return the two pinned dependency declarations compiled into this tool.
///
/// Both orientations retain their PNG and GIF hashes alongside normalized source identities. See
/// [`complete_startup_export`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Fail if a pin is missing or changes to a multi-line form requiring a new identity format.
fn dependencies() -> Result<BTreeMap<&'static str, &'static str>, String> {
    let pins: BTreeMap<_, _> = include_str!("../../Cargo.toml")
        .lines()
        .filter_map(|line| line.split_once(" = "))
        .filter(|&(name, value)| matches!(name, "gif" | "png") && (value.ends_with('"') || value.ends_with('}')))
        .collect();
    if pins.len() != 2 {
        return Err("missing gallery encoder dependency pin".into());
    }
    Ok(pins)
}

/// Stage the `theme` still and timeline from `source` for `geometry`, returning their verified hashes in `batch` order.
///
/// Both orientations retain their PNG and GIF hashes alongside normalized source identities. See
/// [`complete_startup_export`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject missing or inconsistent samples, codec failures and staging failures before publication.
fn capture(
    source: &Path,
    theme: &str,
    geometry: Geometry,
    batch: &mut Batch,
) -> Result<Capture, String> {
    let (shape, suffix) = match geometry {
        Geometry::Landscape => ("Landscape", ""),
        Geometry::Portrait => ("Portrait", "-portrait"),
    };
    let stem = format!("{theme}{suffix}");
    let still = Image::full(source, &format!("{theme}-{shape}-{STILL_MS}"), geometry)?;
    let directory = source.join("animation");
    let mut samples = Vec::new();
    for time in (0..CYCLE_MS).step_by(usize::from(SAMPLE_MS)) {
        let sample = Image::full(&directory, &format!("{theme}-{shape}-{time:04}"), geometry)?;
        if time == STILL_MS && sample != still {
            return Err(format!("{stem}: still differs from its {time} ms animation sample"));
        }
        samples.push(sample);
    }
    let png = still.png().map_err(|error| format!("{stem}: {error}"))?;
    let gif = encode(&samples).map_err(|error| format!("{stem}: {error}"))?;
    batch.stage(format!("{stem}.png").into(), &png)?;
    batch.stage(format!("{stem}.gif").into(), &gif)?;
    event(
        "gallery",
        "verified",
        format_args!(
            "kind=startup theme={theme} geometry={shape} samples={} cycle_ms={CYCLE_MS} gif_bytes={} png_bytes={}",
            samples.len(),
            gif.len(),
            png.len()
        ),
    )?;
    Ok(Capture {
        theme: theme.to_owned(),
        geometry,
        png_sha256: sha(&png),
        gif_sha256: sha(&gif),
    })
}

/// Stage all matched startup pairs under `source` followed by their capture record in `batch`.
/// Return success after staging the manifest last.
///
/// Both orientations retain their PNG and GIF hashes alongside normalized source identities. See
/// [`complete_startup_export`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject missing orientations, bad captures or manifest failures without publishing a partial gallery.
pub(super) fn export(
    source: &Path,
    batch: &mut Batch,
) -> Result<(), String> {
    for shape in ["Landscape", "Portrait"] {
        let themes = names(source, &format!("-{shape}-{STILL_MS}.ppm"), THEMES.len())?;
        if themes.iter().map(String::as_str).ne(THEMES) {
            return Err(format!("expected all {} {shape} themes at {STILL_MS} ms", THEMES.len()));
        }
    }
    let mut captures = Vec::new();
    for theme in THEMES {
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            captures.push(capture(source, theme, geometry, batch)?);
        }
    }
    let manifest = Manifest {
        encoder: concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION")),
        encoder_dependencies: dependencies()?,
        sample_ms: SAMPLE_MS,
        cycle_ms: CYCLE_MS,
        still_ms: STILL_MS,
        lossless_rgb_verified: true,
        source_hash_line_endings: "LF",
        source_sha256: source_hashes()?,
        captures,
    };
    let mut bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|error| format!("encode gallery manifest: {error}"))?;
    bytes.push(b'\n');
    batch.stage("capture.json".into(), &bytes)
}
