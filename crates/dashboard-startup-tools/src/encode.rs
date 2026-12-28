//! Integer resampling, alpha flattening and native asset serialization shared by PNG/GIF.
use dashboard_config::Geometry;
use dashboard_config::startup_asset::{
    Asset,
    ENTRY_BYTES,
    FRAME_BYTES,
    HEADER_BYTES,
    MAGIC,
    MAX_ASSET_BYTES,
    MAX_FRAMES,
    MIN_FRAME_MS,
    VERSION,
    asset_crc32,
    crc32,
};

use crate::{ConvertError as Error, Fit, Options, Output};
impl Output {
    /// Return an empty builder for validated `options` and source duration `total` in milliseconds.
    ///
    /// A start at the 1000 ms end of a PNG fails in [`truncation_trailing_crc_and_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Clamp requested end to `total`; return `Timeline` for an empty/out-of-source clip.
    /// Returns `Options` for a zero rate. The caller admits geometry and source timeline first.
    pub(super) fn new(
        options: &Options,
        total: u32,
    ) -> Result<Self, Error> {
        let end = options.trim_end_ms.min(total);
        if end <= options.trim_start_ms {
            return Err(Error::Timeline);
        }
        Ok(Self {
            geometry: options.geometry,
            frames: Vec::new(),
            previous: Vec::new(),
            bytes: HEADER_BYTES,
            next: options.trim_start_ms,
            end,
            start: options.trim_start_ms,
            step: 1000_u32
                .checked_div(u32::from(options.sample_fps))
                .ok_or(Error::Options)?,
        })
    }

    /// Sample straight-alpha `rgba` (exactly `width` × `height` pixels) until exclusive `source_end` ms.
    ///
    /// `width`/`height` must be nonzero admitted dimensions; `options` must retain this builder's geometry
    /// and rate. Source images arrive in timeline order. Return `Ok(())` if no sample is due.
    /// Resize with the recipe, coalesce adjacent identical pixels and merge final intervals below
    /// 34 ms. A one-ms clip becomes one 34 ms frame in
    /// [`sheet_trim_samples_row_major_cells_and_extends_short_clips_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Return `Dimensions` for invalid source shapes or `Timeline` for overflow.
    /// Return `AssetLimit` or `Frames` when output exceeds the shared bounds.
    /// A malformed internal RGB565 frame returns `Asset`.
    /// Earlier frames/budgets may already be changed on error; discard the builder rather than retry.
    pub(super) fn emit(
        &mut self,
        rgba: &[[u8; 4]],
        width: usize,
        height: usize,
        options: &Options,
        source_end: u32,
    ) -> Result<(), Error> {
        if self.next >= source_end.min(self.end) {
            return Ok(());
        }
        // Every sample in this source interval sees identical pixels. Resize only once.
        while self.next < source_end && self.next < self.end {
            let end = self.next.checked_add(self.step).ok_or(Error::Timeline)?.min(self.end);
            self.next = if self.end.abs_diff(end) < MIN_FRAME_MS {
                self.end
            } else {
                end
            };
        }
        let relative_end = self
            .next
            .checked_sub(self.start)
            .ok_or(Error::Timeline)?
            .max(MIN_FRAME_MS);
        let raw = resize(rgba, width, height, options)?;
        if let Some(last) = self.frames.last_mut().filter(|_| raw == self.previous) {
            last.0 = relative_end;
            return Ok(());
        }
        if self.frames.len() >= MAX_FRAMES {
            return Err(Error::Frames);
        }
        let (encoding, payload) = encode_frame(&raw, self.geometry)?;
        self.bytes = self
            .bytes
            .checked_add(ENTRY_BYTES)
            .and_then(|size| size.checked_add(payload.len()))
            .filter(|size| *size <= MAX_ASSET_BYTES)
            .ok_or(Error::AssetLimit)?;
        self.frames.push((relative_end, encoding, payload));
        self.previous = raw;
        Ok(())
    }

    /// Consume a successfully built animation and return its current-version serialized bytes.
    ///
    /// Write native dimensions, frame deadlines/tags, per-payload and whole-asset CRCs, then run
    /// the shared validator. Two samples retain their exclusive ends and row stride in
    /// [`gif_and_sheet_keep_timing_and_exact_rows_in_both_geometries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Empty output returns `Timeline`, unrepresentable counts return `Frames` and unrepresentable offsets return
    /// `AssetLimit`. An invalid container or mismatched geometry, frame count or duration returns `Asset`.
    pub(super) fn finish(self) -> Result<Vec<u8>, Error> {
        let cycle = self.frames.last().ok_or(Error::Timeline)?.0;
        let count = self.frames.len();
        let mut offset = count
            .checked_mul(ENTRY_BYTES)
            .and_then(|table| HEADER_BYTES.checked_add(table))
            .ok_or(Error::AssetLimit)?;
        let mut out = Vec::with_capacity(self.bytes);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(
            &u16::try_from(HEADER_BYTES)
                .map_err(|_overflow| Error::Asset)?
                .to_le_bytes(),
        );
        out.extend_from_slice(
            &u32::try_from(self.bytes)
                .map_err(|_overflow| Error::AssetLimit)?
                .to_le_bytes(),
        );
        out.extend_from_slice(&self.geometry.width().to_le_bytes());
        out.extend_from_slice(&self.geometry.height().to_le_bytes());
        out.extend_from_slice(&u16::try_from(count).map_err(|_overflow| Error::Frames)?.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(&cycle.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        for frame in &self.frames {
            let (end, encoding, payload) = (frame.0, frame.1, &frame.2);
            out.extend_from_slice(&end.to_le_bytes());
            out.extend_from_slice(
                &u32::try_from(offset)
                    .map_err(|_overflow| Error::AssetLimit)?
                    .to_le_bytes(),
            );
            out.extend_from_slice(
                &u32::try_from(payload.len())
                    .map_err(|_overflow| Error::AssetLimit)?
                    .to_le_bytes(),
            );
            out.extend_from_slice(&crc32(payload).to_le_bytes());
            out.push(encoding);
            out.extend_from_slice(&[0; 3]);
            offset = offset.checked_add(payload.len()).ok_or(Error::AssetLimit)?;
        }
        for (_, _, payload) in self.frames {
            out.extend(payload);
        }
        let crc = asset_crc32(&out).ok_or(Error::Asset)?;
        out.get_mut(28..32)
            .ok_or(Error::Asset)?
            .copy_from_slice(&crc.to_le_bytes());
        let parsed = Asset::parse(&out).map_err(|_invalid| Error::Asset)?;
        if parsed.geometry() != self.geometry || parsed.frame_count() != count || parsed.cycle_ms() != cycle {
            return Err(Error::Asset);
        }
        Ok(out)
    }
}
/// Return row-local RLE for a complete big-endian RGB565 `raw` frame in `geometry`.
///
/// A portrait checkerboard falls back to raw bytes in [`raw_fallback_preserves_native_portrait_stride`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// Control words are little-endian run-minus-one; repeat runs need at least two pixels.
/// Return tag zero and a raw copy when compression does not reduce size. Tag one
/// requests release of spare staging capacity before the builder retains the payload.
/// An allocator may keep more bytes than requested by `Vec::shrink_to_fit`.
///
/// # Errors
///
/// Return `Asset` for a malformed native frame, stride or run length.
fn encode_frame(
    raw: &[u8],
    geometry: Geometry,
) -> Result<(u8, Vec<u8>), Error> {
    let (pixels, tail) = raw.as_chunks::<2>();
    let rows = pixels.chunks_exact(usize::from(geometry.width()));
    if raw.len() != FRAME_BYTES
        || !tail.is_empty()
        || !rows.remainder().is_empty()
        || rows.len() != usize::from(geometry.height())
    {
        return Err(Error::Asset);
    }
    let mut out = Vec::with_capacity(FRAME_BYTES);
    for mut row in rows {
        while let Some(first) = row.first() {
            let repeated = row.iter().take_while(|pixel| **pixel == *first).count();
            let (length, flag) = if repeated > 1 {
                (repeated, 0x8000_u16)
            } else {
                (
                    row.array_windows::<2>()
                        .position(|&[left, right]| left == right)
                        .unwrap_or(row.len()),
                    0_u16,
                )
            };
            let (packet, rest) = row.split_at_checked(length).ok_or(Error::Asset)?;
            let control = u16::try_from(length)
                .map_err(|_overflow| Error::Asset)?
                .checked_sub(1)
                .ok_or(Error::Asset)?
                | flag;
            let data = if repeated > 1 {
                first.as_slice()
            } else {
                packet.as_flattened()
            };
            if out
                .len()
                .checked_add(2)
                .and_then(|size| size.checked_add(data.len()))
                .is_none_or(|size| size >= FRAME_BYTES)
            {
                return Ok((0, raw.to_vec()));
            }
            out.extend_from_slice(&control.to_le_bytes());
            out.extend_from_slice(data);
            row = rest;
        }
    }
    out.shrink_to_fit();
    Ok((1, out))
}

/// Map `screen` display pixels onto `source` pixels after scaling to `scaled`.
///
/// The trailing side gets the odd pixel. Two pixels on five display columns
/// leave one matte column on the left and two on the right in
/// [`odd_margins_and_invalid_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/src/encode.rs).
///
/// # Errors
///
/// Return `Dimensions` on an empty scale or coordinate overflow.
fn axis(
    screen: usize,
    source: usize,
    scaled: usize,
) -> Result<Vec<Option<usize>>, Error> {
    if scaled == 0 || source == 0 {
        return Err(Error::Dimensions);
    }
    let margin = screen.abs_diff(scaled).midpoint(0);
    (0..screen)
        .map(|coord| {
            let local = if scaled > screen {
                coord.checked_add(margin).ok_or(Error::Dimensions)?
            } else if let Some(local) = coord.checked_sub(margin).filter(|value| *value < scaled) {
                local
            } else {
                return Ok(None);
            };
            let index = local
                .checked_mul(source)
                .and_then(|value| value.checked_div(scaled))
                .ok_or(Error::Dimensions)?;
            Ok(Some(index))
        })
        .collect()
}

/// Round `foreground` over `matte` with byte opacity `alpha` in the encoded color space.
///
/// Half-red over blue yields red 128 and blue 127 in
/// [`png_alpha_matte_and_determinism`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Return `Dimensions` if a channel cannot fit a byte. Complementary weights bound the numerator to 65,152.
fn blend(
    foreground: u8,
    matte: u8,
    alpha: u8,
) -> Result<u8, Error> {
    let weighted = u16::from(foreground)
        .checked_mul(u16::from(alpha))
        .ok_or(Error::Dimensions)?;
    let background = u16::from(matte)
        .checked_mul(u16::from(!alpha))
        .ok_or(Error::Dimensions)?;
    let rounded = weighted
        .checked_add(background)
        .and_then(|value| value.checked_add(127))
        .and_then(|value| value.checked_div(255))
        .ok_or(Error::Dimensions)?;
    u8::try_from(rounded).map_err(|_overflow| Error::Dimensions)
}

/// Return one native big-endian RGB565 frame for `rgba` of size `source_width` × `source_height`.
///
/// Four stripes yield centered crops or matte bands under the three `options` fit modes in
/// [`fit_modes_center_letterboxing_crop_and_preserve_every_pixel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
/// Use integer nearest-neighbor sampling and rounded quantization without gamma correction.
///
/// # Errors
///
/// Reject empty or inconsistent source shapes and coordinate overflow before returning pixels.
fn resize(
    rgba: &[[u8; 4]],
    source_width: usize,
    source_height: usize,
    options: &Options,
) -> Result<Vec<u8>, Error> {
    if source_width == 0 || source_height == 0 || source_width.checked_mul(source_height) != Some(rgba.len()) {
        return Err(Error::Dimensions);
    }
    let width = usize::from(options.geometry.width());
    let height = usize::from(options.geometry.height());
    let across = source_width.checked_mul(height).ok_or(Error::Dimensions)?;
    let down = source_height.checked_mul(width).ok_or(Error::Dimensions)?;
    let (scaled_width, scaled_height) = match options.fit {
        Fit::Stretch => (width, height),
        Fit::Contain | Fit::Cover => {
            if (across > down) == (options.fit == Fit::Contain) {
                (width, down.checked_div(source_width).ok_or(Error::Dimensions)?.max(1))
            } else {
                (
                    across.checked_div(source_height).ok_or(Error::Dimensions)?.max(1),
                    height,
                )
            }
        }
    };
    let columns = axis(width, source_width, scaled_width)?;
    let rows = axis(height, source_height, scaled_height)?;
    let mut out = Vec::with_capacity(FRAME_BYTES);
    let [base_red, base_green, base_blue] = options.matte_rgb;
    for vertical in rows {
        for &horizontal in &columns {
            let [red, green, blue] = if let (Some(row), Some(column)) = (vertical, horizontal) {
                let index = row
                    .checked_mul(source_width)
                    .and_then(|start| start.checked_add(column))
                    .ok_or(Error::Dimensions)?;
                let &[red, green, blue, alpha] = rgba.get(index).ok_or(Error::Dimensions)?;
                [
                    blend(red, base_red, alpha)?,
                    blend(green, base_green, alpha)?,
                    blend(blue, base_blue, alpha)?,
                ]
            } else {
                options.matte_rgb
            };
            // The product plus half a denominator fits in u16 even at 255 × 63.
            let channel = |value: u8, limit: u16| {
                u16::from(value)
                    .checked_mul(limit)
                    .and_then(|scaled| scaled.checked_add(127))
                    .and_then(|rounded| rounded.checked_div(255))
                    .ok_or(Error::Dimensions)
            };
            let pixel = (channel(red, 31)? << 11_u32) | (channel(green, 63)? << 5_u32) | channel(blue, 31)?;
            out.extend_from_slice(&pixel.to_be_bytes());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    //! Check retained output storage separately from serialized size.
    use super::{Error, Geometry, Options, Output, axis, blend, encode_frame, resize};

    /// The unmapped edge sits on the trailing side of an odd margin or crop.
    ///
    /// # Panics
    ///
    /// Panics on incorrect centering, unexpected admission or sample-coordinate overflow.
    #[test]
    fn odd_margins_and_invalid_shapes() {
        assert_eq!(
            axis(5, 2, 2),
            Ok(vec![None, Some(0), Some(1), None, None]),
            "odd padding"
        );
        assert_eq!(axis(2, 5, 5), Ok(vec![Some(1), Some(2)]), "odd crop");
        assert_eq!(axis(2, 1, 0), Err(Error::Dimensions), "empty scale");
        assert_eq!(axis(3, usize::MAX, 3), Err(Error::Dimensions), "coordinate product");
        for (width, height) in [(0, 1), (1, 0), (2, 1), (usize::MAX, 2)] {
            assert_eq!(
                resize(&[[0; 4]], width, height, &Options::default()),
                Err(Error::Dimensions),
                "shape {width} x {height}"
            );
        }
        assert_eq!(
            encode_frame(&[0, 0, 0], Geometry::Portrait),
            Err(Error::Asset),
            "partial pixel"
        );
    }

    /// Check every byte opacity against exact endpoints, identity and nearest integer rounding.
    ///
    /// # Panics
    ///
    /// Panics if channel weights, midpoint rounding or 16-bit intermediate bounds change.
    #[test]
    fn opacity_weights_retain_endpoints_and_half_steps() {
        for alpha in 0..=u8::MAX {
            assert_eq!(blend(255, 0, alpha), Ok(alpha), "white over black at {alpha}");
            assert_eq!(blend(0, 255, alpha), Ok(!alpha), "black over white at {alpha}");
            assert_eq!(blend(255, 255, alpha), Ok(255), "maximal weights at {alpha}");
            assert_eq!(
                blend(1, 0, alpha),
                Ok(u8::from(alpha >= 128)),
                "nearest channel at {alpha}"
            );
        }
    }

    /// Return success if both literals surrounding a repeat stay inside their own row.
    ///
    /// # Errors
    ///
    /// Reports an incorrect run length, endian convention or row boundary.
    #[test]
    fn literal_repeat_literal_packets() -> Result<(), String> {
        for geometry in Geometry::ALL {
            let width = usize::from(geometry.width());
            let mut row = vec![[0x12, 0x34]; width];
            *row.first_mut().ok_or("missing first pixel")? = [0x88, 0x99];
            *row.last_mut().ok_or("missing last pixel")? = [0xAA, 0xBB];
            let pixels = row.repeat(usize::from(geometry.height()));
            let (encoding, payload) =
                encode_frame(pixels.as_flattened(), geometry).map_err(|error| error.to_string())?;
            let [low, high] = match geometry {
                Geometry::Landscape => [0x3D, 0x81],
                Geometry::Portrait => [0xED, 0x80],
            };
            let expected = [0, 0, 0x88, 0x99, low, high, 0x12, 0x34, 0, 0, 0xAA, 0xBB];
            if encoding != 1 || payload != expected.repeat(usize::from(geometry.height())) {
                return Err(format!("wrong packet bytes in {geometry:?}"));
            }
        }
        Ok(())
    }

    /// Return success when four solid frames fit the accounted payload budget.
    ///
    /// # Errors
    ///
    /// Reports conversion failure, coalescing of distinct samples or excessive retained allocations.
    #[test]
    fn retained_payloads_fit_serialized_budget() -> Result<(), String> {
        let options = Options::default();
        let mut output = Output::new(&options, 200).map_err(|error| error.to_string())?;
        for (end, red) in [(50, 0), (100, 64), (150, 128), (200, 192)] {
            output
                .emit(&[[red, 0, 0, 255]], 1, 1, &options, end)
                .map_err(|error| error.to_string())?;
        }
        let retained: usize = output.frames.iter().map(|frame| frame.2.capacity()).sum();
        if output.frames.len() != 4 || retained > output.bytes {
            return Err(format!(
                "expected four distinct frames within {} bytes, observed {} frames with {retained} retained bytes",
                output.bytes,
                output.frames.len()
            ));
        }
        Ok(())
    }
}
