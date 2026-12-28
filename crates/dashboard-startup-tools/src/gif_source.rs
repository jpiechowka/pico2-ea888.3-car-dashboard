//! GIF indexed decoding and full-canvas compositing before bounded output sampling.
use core::num::NonZeroU64;
use std::io::Cursor;

use gif::{DisposalMethod, Frame};

use crate::{ConvertError as Error, Converted, GifBackground, GifInfo, MAX_PIXELS, Options, Output};

/// Paint the indexed `frame` over `canvas` of width `stride`, using `global` colors
/// only when a local table is absent. Return success after the final row.
///
/// For Previous disposal, save the rectangle in `restore` before drawing.
/// The second frame temporarily covers red with green in
/// [`gif_disposal_previous_background_and_reserved_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Reject missing palette entries, truncated rows or invalid rectangles.
/// A rejected index may follow earlier writes. Discard both buffers on failure.
fn paint(
    frame: &Frame<'_>,
    canvas: &mut [[u8; 4]],
    stride: usize,
    global: Option<&[u8]>,
    restore: &mut Vec<[u8; 4]>,
) -> Result<(), Error> {
    let (colors, tail) = frame
        .palette
        .as_deref()
        .or(global)
        .ok_or(Error::Palette)?
        .as_chunks::<3>();
    if !tail.is_empty()
        || colors.len() > 256
        || frame
            .transparent
            .is_some_and(|index| usize::from(index) >= colors.len())
    {
        return Err(Error::Palette);
    }
    let width = usize::from(frame.width);
    let height = usize::from(frame.height);
    let left = usize::from(frame.left);
    let top = usize::from(frame.top);
    let right = left.checked_add(width).ok_or(Error::Dimensions)?;
    if width == 0 || height == 0 || right > stride || width.checked_mul(height) != Some(frame.buffer.len()) {
        return Err(Error::Palette);
    }
    restore.clear();
    if frame.dispose == DisposalMethod::Previous {
        restore.reserve_exact(frame.buffer.len());
    }
    let mut rows = canvas.chunks_exact_mut(stride).skip(top);
    for indices in frame.buffer.chunks_exact(width) {
        let row = rows
            .next()
            .and_then(|line| line.get_mut(left..right))
            .ok_or(Error::Dimensions)?;
        if frame.dispose == DisposalMethod::Previous {
            restore.extend_from_slice(row);
        }
        for (&index, pixel) in indices.iter().zip(row) {
            if Some(index) != frame.transparent {
                let &[red, green, blue] = colors.get(usize::from(index)).ok_or(Error::Palette)?;
                *pixel = [red, green, blue, 255];
            }
        }
    }
    Ok(())
}

/// Apply `frame` disposal to the sampled `canvas` with `stride` pixels per row.
///
/// Return success after keeping the image, copying back `restore` or filling with `background`.
/// The test [`gif_disposal_previous_background_and_reserved_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs)
/// restores the first red pixel before the third image.
///
/// # Errors
///
/// Reject missing rows or saved pixels. Earlier rows may already have changed.
fn dispose(
    frame: &Frame<'_>,
    canvas: &mut [[u8; 4]],
    stride: usize,
    mut restore: &[[u8; 4]],
    background: [u8; 4],
) -> Result<(), Error> {
    if matches!(frame.dispose, DisposalMethod::Any | DisposalMethod::Keep) {
        return Ok(());
    }
    let width = usize::from(frame.width);
    let left = usize::from(frame.left);
    let right = left.checked_add(width).ok_or(Error::Dimensions)?;
    if width == 0 || right > stride {
        return Err(Error::Dimensions);
    }
    let mut rows = canvas.chunks_exact_mut(stride).skip(usize::from(frame.top));
    for _ in 0..frame.height {
        let row = rows
            .next()
            .and_then(|line| line.get_mut(left..right))
            .ok_or(Error::Dimensions)?;
        if frame.dispose == DisposalMethod::Previous {
            let (previous, rest) = restore.split_at_checked(width).ok_or(Error::Dimensions)?;
            row.copy_from_slice(previous);
            restore = rest;
        } else {
            row.fill(background);
        }
    }
    Ok(())
}

impl GifInfo {
    /// Decode bounded `source` using validated `options`; return validated asset and full-source metadata.
    ///
    /// Preflight limits images/rectangles/time; decoder checks LZW end codes and canvas containment.
    /// Its one-MiB indexed-frame limit excludes RGBA canvas, Previous-disposal backup and output.
    /// Local palettes override global; transparent indices preserve canvas pixels. Emit before
    /// disposal, then restore the chosen background or saved rectangle. All source images are
    /// decoded even outside the clip. Previous disposal restores the original red pixel in
    /// [`gif_disposal_previous_background_and_reserved_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Decoder, palette and output failures discard partial work.
    pub(super) fn convert_gif(
        &self,
        source: &[u8],
        options: &Options,
    ) -> Result<Converted, Error> {
        let mut settings = gif::DecodeOptions::new();
        settings.set_color_output(gif::ColorOutput::Indexed);
        let bytes = u64::try_from(MAX_PIXELS).map_err(|_overflow| Error::Dimensions)?;
        settings.set_memory_limit(gif::MemoryLimit::Bytes(
            NonZeroU64::new(bytes).ok_or(Error::Dimensions)?,
        ));
        settings.check_frame_consistency(true);
        settings.check_lzw_end_code(true);
        let mut reader = settings
            .read_info(Cursor::new(source))
            .map_err(|_invalid| Error::Decode)?;
        let global = reader.global_palette().map(<[u8]>::to_vec);

        let background = match (options.gif_background, global.as_deref()) {
            (GifBackground::Logical, Some(table)) => {
                let index = reader.bg_color().ok_or(Error::Palette)?;
                let &[red, green, blue] = table.as_chunks::<3>().0.get(index).ok_or(Error::Palette)?;
                [red, green, blue, 255]
            }
            (GifBackground::Logical, None) | (GifBackground::Transparent, _) => [0; 4],
        };
        let width = usize::try_from(self.canvas.width).map_err(|_overflow| Error::Dimensions)?;
        let height = usize::try_from(self.canvas.height).map_err(|_overflow| Error::Dimensions)?;
        let mut canvas = vec![background; self.canvas.pixels];
        let mut restore = Vec::new();
        let mut output = Output::new(options, self.total)?;
        let trim_end_ms = output.end;
        let timing_changed = self.durations.iter().any(|duration| *duration != output.step);
        let mut time = 0_u32;
        for &duration in &self.durations {
            let frame = reader
                .read_next_frame()
                .map_err(|_invalid| Error::Decode)?
                .ok_or(Error::Decode)?;
            paint(frame, &mut canvas, width, global.as_deref(), &mut restore)?;
            time = time.checked_add(duration).ok_or(Error::Timeline)?;
            output.emit(&canvas, width, height, options, time)?;
            dispose(frame, &mut canvas, width, &restore, background)?;
        }
        if reader.read_next_frame().map_err(|_invalid| Error::Decode)?.is_some() {
            return Err(Error::Frames);
        }
        let asset = output.finish()?;
        Ok(Converted {
            asset,
            source_width: self.canvas.width,
            source_height: self.canvas.height,
            source_frames: u16::try_from(self.durations.len()).map_err(|_overflow| Error::Frames)?,
            source_duration_ms: self.total,
            zero_delay_frames: self.zero,
            timing_changed,
            trim_end_ms,
        })
    }
}
