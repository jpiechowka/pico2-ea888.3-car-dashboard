//! Static PNG decoding, RGBA normalization and row-major sprite extraction.
use std::io::Cursor;

use crate::{
    ConvertError as Error,
    Converted,
    Dimensions,
    MAX_PIXELS,
    MAX_SOURCE_FRAMES,
    MAX_SOURCE_MS,
    Options,
    Output,
    SourceKind,
};

/// Return row-major RGBA pixels from bounded `source` matching the admitted `canvas`.
///
/// A half-transparent red pixel keeps its original opacity until matte conversion in
/// [`png_alpha_matte_and_determinism`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Reject animation, decoder failures, incorrect output dimensions and unsupported sample formats.
fn decode(
    source: &[u8],
    canvas: &Dimensions,
) -> Result<Vec<[u8; 4]>, Error> {
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(source), png::Limits { bytes: 8 * 1024 * 1024 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_invalid| Error::Decode)?;
    if reader.info().animation_control.is_some() {
        return Err(Error::Unsupported);
    }
    let len = reader
        .output_buffer_size()
        .filter(|length| *length <= MAX_PIXELS * 4)
        .ok_or(Error::Dimensions)?;
    let mut samples = vec![0; len];
    let info = reader.next_frame(&mut samples).map_err(|_invalid| Error::Decode)?;
    reader.finish().map_err(|_invalid| Error::Decode)?;

    let channels = info.color_type.samples();
    if info.width != canvas.width
        || info.height != canvas.height
        || info.color_type == png::ColorType::Indexed
        || info.bit_depth != png::BitDepth::Eight
        || canvas.pixels.checked_mul(channels) != Some(info.buffer_size())
    {
        return Err(Error::Decode);
    }
    let mut rgba = Vec::with_capacity(canvas.pixels);
    for pixel in samples
        .get(..info.buffer_size())
        .ok_or(Error::Decode)?
        .chunks_exact(channels)
    {
        rgba.push(match *pixel {
            [gray] => [gray, gray, gray, 255],
            [gray, alpha] => [gray, gray, gray, alpha],
            [red, green, blue] => [red, green, blue, 255],
            [red, green, blue, alpha] => [red, green, blue, alpha],
            _ => return Err(Error::Decode),
        });
    }
    Ok(rgba)
}

impl Dimensions {
    /// Decode bounded `source` after PNG preflight using already validated `options`; return native asset facts.
    ///
    /// Expand palette/low-bit samples and strip 16-bit channels to eight bits; ignore text/ICC data.
    /// The decoder has an 8 MiB allocation budget in addition to caller-owned RGBA/output buffers.
    /// A static PNG lasts 1000 ms; sprites require exact grid division and bounded count/duration.
    /// A half-alpha red pixel over blue becomes `0x800F` in [`png_alpha_matte_and_determinism`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Grid, framing, decoder and output errors discard all temporary buffers.
    /// The caller checks source bytes and recipe limits first.
    pub(super) fn convert_png(
        &self,
        source: &[u8],
        options: &Options,
    ) -> Result<Converted, Error> {
        let rgba = decode(source, self)?;
        let (width, height) = (self.width, self.height);
        let (cols, rows, frame_ms) = if options.kind == SourceKind::SpriteSheet {
            let sheet = options.sheet.ok_or(Error::Options)?;
            if sheet.columns == 0
                || sheet.rows == 0
                || sheet.frame_ms == 0
                || !width.is_multiple_of(u32::from(sheet.columns))
                || !height.is_multiple_of(u32::from(sheet.rows))
            {
                return Err(Error::Options);
            }
            (
                usize::from(sheet.columns),
                usize::from(sheet.rows),
                u32::from(sheet.frame_ms),
            )
        } else {
            if options.sheet.is_some() {
                return Err(Error::Options);
            }
            (1, 1, 1000)
        };
        let count = cols
            .checked_mul(rows)
            .filter(|frames| *frames <= MAX_SOURCE_FRAMES)
            .ok_or(Error::Frames)?;

        let source_frames = u16::try_from(count).map_err(|_overflow| Error::Frames)?;
        let total = u32::from(source_frames)
            .checked_mul(frame_ms)
            .filter(|time| *time <= MAX_SOURCE_MS)
            .ok_or(Error::Timeline)?;
        let mut output = Output::new(options, total)?;
        let trim_end_ms = output.end;
        let timing_changed = count > 1 && frame_ms != output.step;
        let stride = usize::try_from(width).map_err(|_overflow| Error::Dimensions)?;
        let lines = usize::try_from(height).map_err(|_overflow| Error::Dimensions)?;
        if count == 1 {
            output.emit(&rgba, stride, lines, options, total)?;
        } else {
            let cell_width = stride.checked_div(cols).ok_or(Error::Options)?;
            let cell_height = lines.checked_div(rows).ok_or(Error::Options)?;
            let strip = cell_height.checked_mul(stride).ok_or(Error::Dimensions)?;
            let mut cell = Vec::with_capacity(cell_width.checked_mul(cell_height).ok_or(Error::Dimensions)?);
            let mut end = 0_u32;
            for band in rgba.chunks_exact(strip) {
                for start in (0..stride).step_by(cell_width) {
                    let right = start.checked_add(cell_width).ok_or(Error::Dimensions)?;
                    cell.clear();
                    for row in band.chunks_exact(stride) {
                        cell.extend_from_slice(row.get(start..right).ok_or(Error::Dimensions)?);
                    }
                    end = end.checked_add(frame_ms).ok_or(Error::Timeline)?;
                    output.emit(&cell, cell_width, cell_height, options, end)?;
                }
            }
            if end != total {
                return Err(Error::Frames);
            }
        }
        Ok(Converted {
            asset: output.finish()?,
            source_width: width,
            source_height: height,
            source_frames,
            source_duration_ms: total,
            zero_delay_frames: 0,
            timing_changed,
            trim_end_ms,
        })
    }
}
