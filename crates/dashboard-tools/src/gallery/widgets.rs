//! Validate each native widget crop against both the admitted EAV placement and the full rendered frame.
use alloc::collections::BTreeSet;
use std::path::Path;

use dashboard_config::{Geometry, MAX_FILE_BYTES, PixelRect, Span, decode};
use dashboard_config_tools::{SnapshotError, read_bounded};

use super::{Batch, Image, check_stem};
use crate::event;

/// Exact column order emitted by the host widget example.
const HEADER: &str = "stem\tchannel\tstyle\tspan\tx\ty\twidth\theight\tcanonical_value";
/// Eight channels, eighteen gauge styles and sizes, eighteen ignition previews and four warnings.
const CASES: usize = 48;

/// Read the sole widget from `source` for `stem` and check its `span` and pixel `rect`.
/// Return the orientation used to decode the full frame.
///
/// A shifted TSV crop is rejected against the encoded widget configuration. See
/// [`placement_is_bound_to_the_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/widgets.rs).
///
/// # Errors
/// Reject missing or inadmissible EAVs, multiple widgets, incorrect orientation, span or crop coordinates.
fn layout(
    source: &Path,
    stem: &str,
    span: &str,
    rect: PixelRect,
) -> Result<Geometry, String> {
    let bytes = read_bounded(&source.join("configs").join(format!("{stem}.eav")), MAX_FILE_BYTES)
        .map_err(|error| format!("{stem}.eav: {error}"))?;
    let accepted = decode(&bytes).map_err(|error| format!("{stem}.eav: {}", SnapshotError::Config(error)))?;
    let config = accepted.config();
    let geometry = config.orientation.geometry();
    let placement = config.widgets.first().ok_or("missing fixture widget")?.placement;
    let size = match placement.span {
        Span::OneByOne => "OneByOne",
        Span::TwoByOne => "TwoByOne",
        Span::TwoByTwo => "TwoByTwo",
    };
    if config.widgets.len() != 1
        || size != span
        || placement.rect_in(geometry) != Some(rect)
        || stem.contains("-portrait") != (geometry == Geometry::Portrait)
    {
        return Err(format!("{stem}: crop does not match the admitted widget layout"));
    }
    Ok(geometry)
}

/// Compare `crop` with `rect` in the complete `frame`, row by row using its native stride.
///
/// Changing the last RGB pixel must invalidate a crop even with matching dimensions. See
/// [`crop_must_match_native_rows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/widgets.rs).
///
/// # Errors
/// Return an error if dimensions, bounds or any RGB values disagree.
fn compare(
    frame: &Image,
    crop: &Image,
    rect: PixelRect,
) -> Result<(), String> {
    if frame.width == 0
        || crop.width != rect.width
        || crop.height != rect.height
        || rect.x.checked_add(rect.width).is_none_or(|right| right > frame.width)
        || rect
            .y
            .checked_add(rect.height)
            .is_none_or(|bottom| bottom > frame.height)
    {
        return Err("invalid crop bounds".into());
    }
    let expected = frame
        .pixels
        .chunks_exact(usize::from(frame.width))
        .skip(usize::from(rect.y))
        .take(usize::from(rect.height))
        .flat_map(|row| row.iter().skip(usize::from(rect.x)).take(usize::from(rect.width)));
    if crop.pixels.iter().ne(expected) {
        return Err("crop pixels differ from the full frame".into());
    }
    Ok(())
}

/// Stage the verified PNG pair for a coverage `row` from `source` in `batch`, recording the name in `seen`.
/// Return success only after staging both full and cropped images.
///
/// A duplicate TSV name blocks publication before either member of a PNG pair is replaced. See
/// [`widget_pairs_publish_together`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject malformed rows, bad names or placements, duplicate inputs, mismatched pixels and write errors.
fn pair(
    source: &Path,
    row: &str,
    seen: &mut BTreeSet<String>,
    batch: &mut Batch,
) -> Result<(), String> {
    let [stem, channel, style, span, left, top, width, height, value]: [&str; 9] = row
        .split('\t')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|fields: Vec<_>| format!("expected 9 TSV columns, found {}", fields.len()))?;
    check_stem(stem)?;
    if !seen.insert(stem.to_owned()) || channel.is_empty() || style.is_empty() || value.is_empty() {
        return Err(format!("duplicate or incomplete widget row for {stem}"));
    }
    let output = if stem.starts_with("ignition-") {
        "ignition"
    } else if stem.starts_with("widget-") || stem.starts_with("gauge-") {
        "widgets"
    } else {
        return Err("unknown widget gallery filename prefix".into());
    };
    let coordinate = |field: &str| {
        field
            .parse::<u16>()
            .map_err(|error| format!("{stem}: pixel coordinate: {error}"))
    };
    let rect = PixelRect {
        x: coordinate(left)?,
        y: coordinate(top)?,
        width: coordinate(width)?,
        height: coordinate(height)?,
    };
    let geometry = layout(source, stem, span, rect)?;
    let frame = Image::full(&source.join("full"), stem, geometry)?;
    let crop = Image::read(&source.join(format!("{stem}.ppm")), rect.width, rect.height)
        .map_err(|error| format!("{stem}.ppm: {error}"))?;
    compare(&frame, &crop, rect).map_err(|error| format!("{stem}: {error}"))?;
    batch.stage(format!("{output}/full/{stem}.png").into(), &frame.png()?)?;
    batch.stage(format!("{output}/{stem}.png").into(), &crop.png()?)
}

/// Read the complete coverage TSV in `source` and stage its full frames and crops under `batch`.
/// Return success once every case has been staged and logged.
///
/// A duplicate TSV name blocks publication before either member of a PNG pair is replaced. See
/// [`widget_pairs_publish_together`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject TSVs over 64 KiB, bad headers, wrong case counts, invalid pairs and staging failures.
pub(super) fn export(
    source: &Path,
    batch: &mut Batch,
) -> Result<(), String> {
    let bytes =
        read_bounded(&source.join("coverage.tsv"), 64 * 1024).map_err(|error| format!("read coverage.tsv: {error}"))?;
    let text = String::from_utf8(bytes).map_err(|error| format!("coverage.tsv: {error}"))?;
    let mut rows = text.lines();
    if rows.next() != Some(HEADER) || rows.clone().count() != CASES {
        return Err(format!("expected widget coverage.tsv header and {CASES} cases"));
    }
    let mut seen = BTreeSet::new();
    for (line, row) in (2_usize..).zip(rows) {
        pair(source, row, &mut seen, batch).map_err(|error| format!("coverage.tsv line {line}: {error}"))?;
    }
    event(
        "gallery",
        "verified",
        format_args!("kind=widgets crops={CASES} full_frames={CASES}"),
    )
}

#[cfg(test)]
mod tests {
    //! Coverage admission checks for native crops and the separate display configuration.
    use std::fs;

    use dashboard_config::{Channel, Placement, default_config, default_widget, encode, validate};
    use tempfile::tempdir;

    use super::{Geometry, Image, MAX_FILE_BYTES, PixelRect, Span, compare, layout};
    use crate::checks::{Checked as _, check, check_eq};

    /// Check the full-frame row stride, a colour mismatch, a shifted crop and coordinate overflow.
    ///
    /// # Errors
    /// Return the first unexpected crop admission or rejection.
    #[test]
    fn crop_must_match_native_rows() -> Result<(), String> {
        let frame = Image {
            width: 3,
            height: 2,
            pixels: (0_u8..6).map(|red| [red, 0, 0]).collect(),
        };
        let mut crop = Image {
            width: 2,
            height: 2,
            pixels: vec![[1, 0, 0], [2, 0, 0], [4, 0, 0], [5, 0, 0]],
        };
        let area = PixelRect {
            x: 1,
            y: 0,
            width: 2,
            height: 2,
        };
        compare(&frame, &crop, area)?;
        for offset in [0_u16, 2, u16::MAX] {
            check!(compare(&frame, &crop, PixelRect { x: offset, ..area }).is_err());
        }
        *crop.pixels.last_mut().checked()? = [5, 0, 1];
        check!(compare(&frame, &crop, area).is_err());
        Ok(())
    }

    /// Check TSV span and geometry against a real validated EAV and reject a malformed configuration.
    ///
    /// # Errors
    /// Return fixture setup failures or an unexpected layout validation result.
    #[test]
    fn placement_is_bound_to_the_configuration() -> Result<(), String> {
        let folder = tempdir().checked()?;
        let configs = folder.path().join("configs");
        fs::create_dir_all(&configs).checked()?;
        let path = configs.join("widget-boost.eav");
        let mut raw = default_config();
        raw.widgets.clear();
        let placement = Placement {
            column: 0,
            row: 0,
            span: Span::TwoByOne,
        };
        raw.widgets
            .push(default_widget(Channel::Boost, 1, 1, placement))
            .checked()?;
        let accepted = validate(raw).checked()?;
        let mut storage = vec![0; MAX_FILE_BYTES];
        fs::write(&path, encode(&accepted, &mut storage).checked()?).checked()?;
        let rect = PixelRect {
            x: 0,
            y: 26,
            width: 160,
            height: 107,
        };
        check_eq!(
            layout(folder.path(), "widget-boost", "TwoByOne", rect)?,
            Geometry::Landscape
        );
        check!(layout(folder.path(), "widget-boost", "TwoByTwo", rect).is_err());
        check!(layout(folder.path(), "widget-boost", "TwoByOne", PixelRect { y: 25, ..rect }).is_err());
        fs::write(path, b"EAV1").checked()?;
        check!(layout(folder.path(), "widget-boost", "TwoByOne", rect).is_err());
        Ok(())
    }
}
