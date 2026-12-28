//! Integer resampling, alpha flattening and native asset serialization shared by PNG/GIF.
use dashboard_config::Geometry;
use dashboard_config::startup_asset::*;

use crate::{ConvertError as Error, Fit, Options};
/// Append-only converted animation builder; discard it after any `emit` error.
pub(super) struct Output {
    /// Immutable native output shape/stride, captured from admitted options.
    geometry: Geometry,
    /// Relative exclusive end milliseconds, encoding tag (0 raw/1 RLE), owned payload per frame.
    frames: Vec<(u32, u8, Vec<u8>)>,
    /// Last emitted full RGB565 frame for adjacent identical-frame coalescing; initially empty.
    previous: Vec<u8>,
    /// Header, table and payload byte budget; may have advanced before an `emit` error.
    bytes: usize,
    /// Absolute source time in milliseconds of the next sample, monotonically advancing to end.
    next: u32,
    /// Exclusive absolute source end, clamped to source duration.
    pub(super) end: u32,
    /// Absolute source clip start; serialized frame deadlines subtract this value.
    start: u32,
    /// Integer sample step floor(1000 / admitted fps), 50..=1000 ms.
    step: u32,
}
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

    /// Sample straight-alpha `rgba` (exactly `w` × `h` × 4 bytes) until exclusive `source_end` ms.
    ///
    /// `w`/`h` must be nonzero admitted dimensions; `options` must retain this builder's geometry
    /// and rate. Source images arrive in timeline order. Return `Ok(())` if no sample is due.
    /// Resize with the recipe, coalesce adjacent identical pixels and merge final intervals below
    /// 34 ms. A one-ms clip becomes one 34 ms frame in
    /// [`sheet_trim_samples_row_major_cells_and_extends_short_clips_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Return `AssetLimit` or `Frames` when output exceeds the shared bounds.
    /// Earlier frames/budgets may already be changed on error; discard the builder rather than retry.
    pub(super) fn emit(
        &mut self,
        rgba: &[u8],
        w: usize,
        h: usize,
        options: &Options,
        source_end: u32,
    ) -> Result<(), Error> {
        while self.next < source_end && self.next < self.end {
            let mut end = (self.next + self.step).min(self.end);
            if self.end - end < MIN_FRAME_MS {
                end = self.end;
            }
            let relative_end = (end - self.start).max(MIN_FRAME_MS);
            let raw = resize(rgba, w, h, options);
            if let Some(last) = self.frames.last_mut().filter(|_| raw == self.previous) {
                last.0 = relative_end;
            } else {
                let encoded = encode_frame(&raw, self.geometry);
                let encoding = if encoded.len() < raw.len() { 1 } else { 0 };
                let payload = if encoding == 1 { encoded } else { raw.clone() };
                self.bytes = self
                    .bytes
                    .checked_add(ENTRY_BYTES + payload.len())
                    .filter(|n| *n <= MAX_ASSET_BYTES)
                    .ok_or(Error::AssetLimit)?;
                if self.frames.len() >= MAX_FRAMES {
                    return Err(Error::Frames);
                }
                self.frames.push((relative_end, encoding, payload));
                self.previous = raw;
            }
            self.next = end;
        }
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
    /// Empty output returns `Timeline`, unrepresentable counts return `Frames` and an
    /// invalid container or mismatched geometry, frame count or duration returns `Asset`.
    pub(super) fn finish(self) -> Result<Vec<u8>, Error> {
        let cycle = self.frames.last().ok_or(Error::Timeline)?.0;
        let count = self.frames.len();
        let table_end = HEADER_BYTES + count * ENTRY_BYTES;
        let mut out = Vec::with_capacity(self.bytes);
        out.resize(table_end, 0);
        out[..8].copy_from_slice(MAGIC);
        put16(&mut out, 8, VERSION);
        put16(&mut out, 10, 32);
        put32(&mut out, 12, self.bytes as u32);
        put16(&mut out, 16, self.geometry.width());
        put16(&mut out, 18, self.geometry.height());
        put16(&mut out, 20, u16::try_from(count).map_err(|_overflow| Error::Frames)?);
        put32(&mut out, 24, cycle);
        for (index, (end, encoding, payload)) in self.frames.into_iter().enumerate() {
            let at = HEADER_BYTES + index * ENTRY_BYTES;
            let offset = out.len() as u32;
            put32(&mut out, at, end);
            put32(&mut out, at + 4, offset);
            put32(&mut out, at + 8, payload.len() as u32);
            put32(&mut out, at + 12, crc32(&payload));
            out[at + 16] = encoding;
            out.extend(payload);
        }
        let crc = asset_crc32(&out).ok_or(Error::Asset)?;
        put32(&mut out, 28, crc);
        let parsed = Asset::parse(&out).map_err(|_invalid| Error::Asset)?;
        if parsed.geometry() != self.geometry || parsed.frame_count() != count || parsed.cycle_ms() != cycle {
            return Err(Error::Asset);
        }
        Ok(out)
    }
}
/// Store `v` little-endian at byte offset `at` in `b`.
///
/// Offset eight carries the format version in [`conversion_emits_current_native_asset_format`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Panics
///
/// Panics if fewer than two bytes are available at the admitted offset.
fn put16(
    b: &mut [u8],
    at: usize,
    v: u16,
) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
/// Store `v` little-endian at byte offset `at` in `b`.
///
/// Offset 24 carries a 200 ms cycle in [`gif_resampling_and_loop_seeks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Panics
///
/// Panics if fewer than four bytes are available at the admitted offset.
fn put32(
    b: &mut [u8],
    at: usize,
    v: u32,
) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
/// Return row-local RLE for a complete big-endian RGB565 `raw` frame in `geometry`.
///
/// A portrait checkerboard falls back to raw bytes in [`raw_fallback_preserves_native_portrait_stride`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// Control words are little-endian run-minus-one; repeat runs need at least two pixels.
/// Fall back to an owned raw copy as soon as RLE is not smaller. Caller guarantees the exact
/// native frame length/stride; this encoder is not an admission boundary for arbitrary bytes.
fn encode_frame(
    raw: &[u8],
    geometry: Geometry,
) -> Vec<u8> {
    let width = usize::from(geometry.width());
    let mut out = Vec::with_capacity(FRAME_BYTES);
    for row in raw.chunks_exact(width * 2) {
        let mut x = 0;
        while x < width {
            let mut run = 1;
            while x + run < width && row[x * 2..x * 2 + 2] == row[(x + run) * 2..(x + run) * 2 + 2] {
                run += 1;
            }
            if run >= 2 {
                out.extend_from_slice(&(0x8000 | (run as u16 - 1)).to_le_bytes());
                out.extend_from_slice(&row[x * 2..x * 2 + 2]);
                x += run;
            } else {
                let start = x;
                x += 1;
                while x < width {
                    if x + 1 < width && row[x * 2..x * 2 + 2] == row[(x + 1) * 2..(x + 1) * 2 + 2] {
                        break;
                    }
                    x += 1;
                }
                out.extend_from_slice(&(x as u16 - start as u16 - 1).to_le_bytes());
                out.extend_from_slice(&row[start * 2..x * 2]);
            }
            if out.len() >= FRAME_BYTES {
                return raw.to_vec();
            }
        }
    }
    out
}
/// Return one native big-endian RGB565 frame from straight-alpha `rgba`, dimensions `w`/`h`, recipe `o`.
///
/// Four stripes yield centered crops or matte bands in
/// [`fit_modes_center_letterboxing_crop_and_preserve_every_pixel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// Caller guarantees nonzero admitted dimensions and exactly four bytes per source pixel.
/// Use centered integer nearest-neighbor contain/cover/stretch, rounded byte-domain alpha/matte
/// blending and rounded 5/6/5 quantization; no gamma-linear or ICC transformation is performed.
/// Invalid internal shape assumptions can panic; public conversion validates them before calling.
fn resize(
    rgba: &[u8],
    w: usize,
    h: usize,
    o: &Options,
) -> Vec<u8> {
    let mut out = vec![0; FRAME_BYTES];
    let width = usize::from(o.geometry.width());
    let height = usize::from(o.geometry.height());
    // Integer nearest-neighbor, centered contain/cover and deterministic alpha matte.
    let (scaled_w, scaled_h) = match o.fit {
        Fit::Stretch => (width, height),
        Fit::Contain => {
            if w * height > h * width {
                (width, (h * width / w).max(1))
            } else {
                ((w * height / h).max(1), height)
            }
        }
        Fit::Cover => {
            if w * height > h * width {
                ((w * height / h).max(width), height)
            } else {
                (width, (h * width / w).max(height))
            }
        }
    };
    let ox = (width as i32 - scaled_w as i32) / 2;
    let oy = (height as i32 - scaled_h as i32) / 2;
    for y in 0..height {
        for x in 0..width {
            let sx = x as i32 - ox;
            let sy = y as i32 - oy;
            let mut rgb = o.matte_rgb;
            if sx >= 0 && sy >= 0 && (sx as usize) < scaled_w && (sy as usize) < scaled_h {
                let at = (((sy as usize * h / scaled_h).min(h - 1)) * w + (sx as usize * w / scaled_w).min(w - 1)) * 4;
                let alpha = u32::from(rgba[at + 3]);
                for c in 0..3 {
                    rgb[c] = ((u32::from(rgba[at + c]) * alpha + u32::from(rgb[c]) * (255 - alpha) + 127) / 255) as u8;
                }
            }
            // Round each channel before packing. At most 255 * 63 + 127 fits in u16.
            let [red, green, blue] = rgb;
            let red = (u16::from(red) * 31 + 127) / 255;
            let green = (u16::from(green) * 63 + 127) / 255;
            let blue = (u16::from(blue) * 31 + 127) / 255;
            let pixel = (red << 11) | (green << 5) | blue;
            out[(y * width + x) * 2..(y * width + x) * 2 + 2].copy_from_slice(&pixel.to_be_bytes());
        }
    }
    out
}
