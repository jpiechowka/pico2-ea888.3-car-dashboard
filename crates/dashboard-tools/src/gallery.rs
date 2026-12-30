//! Convert only the native RGB888 P6 fixtures emitted by the three host examples.
//! Each command checks every output before replacing any published image.
use alloc::collections::BTreeSet;
use core::array::from_fn;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use dashboard_config::Geometry;
use dashboard_config_tools::read_bounded;
use tempfile::TempDir;

use crate::event;

mod animation;
mod startup;
#[cfg(test)]
mod tests;
mod widgets;

/// Absolute repository root of this build, used only to find source hashes and published probe names.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
/// Exact gallery subcommand form after the binary name.
const USAGE: &str = "usage: dashboard-tools gallery startup|probe|widgets SOURCE DEST";

/// Run one gallery conversion from `args` (kind, PPM input directory, destination directory).
/// Return success after all verified files and the completion event are published.
///
/// A complete export publishes every theme in both orientations and the checked manifest. See
/// [`complete_startup_export`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject malformed arguments, missing or inconsistent fixtures, codec failures and I/O errors.
/// A failed final rename may leave earlier verified files replaced. The startup manifest goes last.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter();
    let [Some(kind), Some(source), Some(destination), None] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    let Some(command @ ("startup" | "probe" | "widgets")) = kind.to_str() else {
        return Err(USAGE.into());
    };
    if source.is_empty() || destination.is_empty() {
        return Err(USAGE.into());
    }
    let input = Path::new(source);
    let output = Path::new(destination);
    event("gallery", "prepare", format_args!("kind={command} format=RGB888"))?;
    fs::create_dir_all(output).map_err(|error| format!("create gallery destination: {error}"))?;
    let mut batch = Batch {
        staging: TempDir::new_in(output).map_err(|error| format!("stage gallery: {error}"))?,
        files: Vec::new(),
    };
    match command {
        "startup" => startup::export(input, &mut batch)?,
        "probe" => {
            probe(
                input,
                Path::new(ROOT).join("docs/images/ble-probe").as_path(),
                &mut batch,
            )?;
        }
        "widgets" => widgets::export(input, &mut batch)?,
        _ => return Err(USAGE.into()),
    }
    let count = batch.files.len();
    event(
        "gallery",
        "publish",
        format_args!("kind={command} verified_files={count}"),
    )?;
    batch.publish(output)?;
    event(
        "gallery",
        "complete",
        format_args!("kind={command} published_files={count}"),
    )
}

/// Verified files in publication order, staged on the destination filesystem.
struct Batch {
    /// Private disposable directory owned until publication or an error.
    staging: TempDir,
    /// Distinct relative paths from trusted prefixes and validated fixture names.
    files: Vec<PathBuf>,
}

impl Batch {
    /// Stage `bytes` at a checked relative `name`, returning success after an exact reread.
    ///
    /// A directory occupying a later output path must leave an earlier manifest unchanged. See
    /// [`missing_coverage_or_bad_destination_preserves_prior_results`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
    ///
    /// # Errors
    /// Reject duplicate paths, failed writes or a readback mismatch before publication.
    fn stage(
        &mut self,
        name: PathBuf,
        bytes: &[u8],
    ) -> Result<(), String> {
        if self.files.contains(&name) {
            return Err(format!("duplicate output {}", name.display()));
        }
        let target = self.staging.path().join(&name);
        fs::create_dir_all(target.parent().ok_or("missing staging directory")?)
            .map_err(|error| format!("create staging directory: {error}"))?;
        fs::write(&target, bytes).map_err(|error| format!("stage {}: {error}", name.display()))?;
        let actual =
            read_bounded(&target, bytes.len()).map_err(|error| format!("read back {}: {error}", name.display()))?;
        if actual != bytes {
            return Err(format!("readback mismatch for {}", name.display()));
        }
        self.files.push(name);
        Ok(())
    }

    /// Replace each verified file under `destination` after inspecting all target paths.
    /// Return success after replacing every target and closing the staging directory.
    ///
    /// A directory occupying a later output path must leave an earlier manifest unchanged. See
    /// [`missing_coverage_or_bad_destination_preserves_prior_results`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
    ///
    /// # Errors
    /// Reject linked subdirectories, non-file targets and I/O failures. Directory creation can precede
    /// failure. Renames are per file, so an interrupted publication can leave a partial update.
    fn publish(
        self,
        destination: &Path,
    ) -> Result<(), String> {
        for name in &self.files {
            let target = destination.join(name);
            for parent in target.ancestors().skip(1).take_while(|path| *path != destination) {
                match parent.symlink_metadata() {
                    Ok(meta) if meta.is_dir() => {}
                    Ok(_) => return Err(format!("invalid output directory for {}", name.display())),
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("check directory for {}: {error}", name.display())),
                }
            }
            match target.symlink_metadata() {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => return Err(format!("invalid output file {}", name.display())),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("check {}: {error}", name.display())),
            }
            fs::create_dir_all(target.parent().ok_or("missing output directory")?)
                .map_err(|error| format!("prepare {}: {error}", name.display()))?;
        }
        for name in self.files {
            fs::rename(self.staging.path().join(&name), destination.join(&name))
                .map_err(|error| format!("publish {}: {error}", name.display()))?;
        }
        self.staging
            .close()
            .map_err(|error| format!("remove staging directory: {error}"))
    }
}

/// One full frame or native crop with no alpha, padding, stride or palette conversion.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Image {
    /// Width in pixels.
    width: u16,
    /// Height in pixels.
    height: u16,
    /// Top-to-bottom rows of RGB888 pixels.
    pixels: Vec<[u8; 3]>,
}

impl Image {
    /// Read a host PPM at `path` with expected `width` and `height` in pixels.
    /// Return the exact RGB pixels in row-major order.
    ///
    /// A mismatched P6 size cannot be interpreted as the expected RGB frame. See
    /// [`p6_requires_exact_rgb_and_dimensions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
    ///
    /// # Errors
    /// Reject a non-file, wrong header, empty geometry, overflow, truncated pixels or trailing bytes.
    fn read(
        path: &Path,
        width: u16,
        height: u16,
    ) -> Result<Self, String> {
        let header = format!("P6\n{width} {height}\n255\n");
        let length = usize::from(width)
            .checked_mul(usize::from(height))
            .filter(|&count| count > 0)
            .and_then(|count| count.checked_mul(3))
            .and_then(|size| size.checked_add(header.len()))
            .ok_or("invalid PPM dimensions")?;
        let bytes = read_bounded(path, length).map_err(|error| format!("read PPM: {error}"))?;
        let data = bytes
            .strip_prefix(header.as_bytes())
            .filter(|_| bytes.len() == length)
            .ok_or_else(|| format!("expected exact {width}x{height} RGB888 P6 frame"))?;
        Ok(Self {
            width,
            height,
            pixels: data.as_chunks::<3>().0.to_vec(),
        })
    }

    /// Read the `stem` PPM under `directory`, returning its complete native `geometry`.
    ///
    /// A renamed BLE scene must use its recorded source pixels without publishing unrelated captures. See
    /// [`probe_aliases_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
    ///
    /// # Errors
    /// Return PPM read or validation errors with the fixture name.
    fn full(
        directory: &Path,
        stem: &str,
        geometry: Geometry,
    ) -> Result<Self, String> {
        Self::read(
            &directory.join(format!("{stem}.ppm")),
            geometry.width(),
            geometry.height(),
        )
        .map_err(|error| format!("{stem}.ppm: {error}"))
    }

    /// Return the encoded PNG after checking dimensions, RGB depth and every decoded pixel.
    ///
    /// A renamed BLE scene must use its recorded source pixels without publishing unrelated captures. See
    /// [`probe_aliases_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
    ///
    /// # Errors
    /// Propagate header, pixel, trailer and decode errors or any mismatch with the source frame.
    fn png(&self) -> Result<Vec<u8>, String> {
        let width = u32::from(self.width);
        let height = u32::from(self.height);
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header().map_err(|error| format!("PNG header: {error}"))?;
        let rgb = self.pixels.as_flattened();
        writer
            .write_image_data(rgb)
            .map_err(|error| format!("PNG pixels: {error}"))?;
        writer.finish().map_err(|error| format!("PNG finish: {error}"))?;
        let mut decoder = png::Decoder::new(bytes.as_slice())
            .read_info()
            .map_err(|error| format!("read PNG: {error}"))?;
        let mut pixels = vec![0; rgb.len()];
        let output = decoder
            .next_frame(&mut pixels)
            .map_err(|error| format!("decode PNG: {error}"))?;
        decoder
            .finish()
            .map_err(|error| format!("check PNG trailer: {error}"))?;
        if output.width != width
            || output.height != height
            || output.color_type != png::ColorType::Rgb
            || output.bit_depth != png::BitDepth::Eight
            || pixels != rgb
        {
            return Err("decoded PNG does not match RGB source".into());
        }
        Ok(bytes)
    }
}

/// Check a single lowercase ASCII `stem` before using it as a generated filename or log field.
/// Return success for one safe path component.
///
/// A reserved device name or path separator cannot become an output stem. See
/// [`missing_coverage_or_bad_destination_preserves_prior_results`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject empty, long, noncanonical and reserved device names, separators and control characters.
fn check_stem(stem: &str) -> Result<(), String> {
    if stem.len() > 80
        || stem.is_empty()
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || matches!(stem, "con" | "prn" | "aux" | "nul")
        || matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
    {
        return Err("invalid gallery filename stem".into());
    }
    Ok(())
}

/// Return sorted fixture names from `directory` after removing the exact `suffix`.
///
/// A renamed BLE scene must use its recorded source pixels without publishing unrelated captures. See
/// [`probe_aliases_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject unreadable directories, malformed names, an empty selection or more than `limit` fixtures.
fn names(
    directory: &Path,
    suffix: &str,
    limit: usize,
) -> Result<BTreeSet<String>, String> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(directory).map_err(|error| format!("scan gallery: {error}"))? {
        let file = entry
            .map_err(|error| format!("read gallery entry: {error}"))?
            .file_name();
        let text = file.to_str().ok_or("non-UTF8 gallery filename")?;
        if let Some(stem) = text.strip_suffix(suffix) {
            check_stem(stem)?;
            if !found.insert(stem.to_owned()) || found.len() > limit {
                return Err(format!("duplicate gallery entry or more than {limit} fixtures"));
            }
        }
    }
    if found.is_empty() {
        return Err(format!("no gallery files ending in {suffix}"));
    }
    Ok(found)
}

/// Convert each curated PNG name in `published` from its `source` PPM into the unpublished `batch`.
///
/// A renamed BLE scene must use its recorded source pixels without publishing unrelated captures. See
/// [`probe_aliases_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Return inventory, input, codec or staging errors. Previously staged images remain private.
fn probe(
    source: &Path,
    published: &Path,
    batch: &mut Batch,
) -> Result<(), String> {
    let scenes = names(published, "-synthetic.png", 256)?;
    for name in &scenes {
        let fixture = match name.as_str() {
            "ngm-identity-success" => "ngm-success-live-05",
            "ngm-identity-failure" => "ngm-refused-live-01",
            other => other,
        };
        let image = Image::full(source, &format!("{fixture}-synthetic"), Geometry::Landscape)?;
        batch.stage(format!("{name}-synthetic.png").into(), &image.png()?)?;
    }
    event(
        "gallery",
        "verified",
        format_args!("kind=probe scenes={} geometry=320x240", scenes.len()),
    )
}
