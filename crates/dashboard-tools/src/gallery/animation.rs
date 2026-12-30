//! Lossless global GIF palette, coalesced holds and independent timeline decoding.
use alloc::collections::{BTreeMap, BTreeSet};

use gif::{ColorOutput, DecodeOptions, DisposalMethod, Encoder, Frame, Repeat};

use super::Image;

/// One renderer sample in GIF centiseconds. One centisecond equals 10 milliseconds.
const SAMPLE_CS: u16 = 5;
/// Sample interval in milliseconds for the fixture names and capture record.
pub(super) const SAMPLE_MS: u16 = SAMPLE_CS * 10;

/// Return a looping GIF for a nonempty sequence of equally sized RGB `samples`.
///
/// Repeated images can share a GIF frame while preserving the original interval duration. See
/// [`gif_merges_identical_intervals_without_losing_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject geometry, colour or delay overflow and any encode or round-trip failure.
pub(super) fn encode(samples: &[Image]) -> Result<Vec<u8>, String> {
    let first = samples.first().ok_or("no GIF samples")?;
    let count = usize::from(first.width)
        .checked_mul(usize::from(first.height))
        .ok_or("GIF size overflow")?;
    let mut colours = BTreeSet::new();
    for sample in samples {
        if sample.width != first.width || sample.height != first.height || count == 0 || sample.pixels.len() != count {
            return Err("GIF samples require matching nonempty RGB frames".into());
        }
        for &pixel in &sample.pixels {
            if colours.insert(pixel) && colours.len() > 256 {
                return Err("257 colours exceed the lossless GIF palette".into());
            }
        }
    }

    let palette: Vec<_> = colours.iter().copied().flatten().collect();
    let lookup: BTreeMap<_, _> = colours.into_iter().zip(0_u8..=u8::MAX).collect();
    let mut encoder = Encoder::new(Vec::new(), first.width, first.height, &palette)
        .map_err(|error| format!("GIF header: {error}"))?;
    encoder
        .set_repeat(Repeat::Infinite)
        .map_err(|error| format!("GIF looping: {error}"))?;
    for run in samples.chunk_by(PartialEq::eq) {
        let frame = run.first().ok_or("empty GIF run")?;
        let duration = u16::try_from(run.len()).map_err(|error| format!("GIF run length: {error}"))?;
        let delay = duration.checked_mul(SAMPLE_CS).ok_or("GIF delay overflow")?;
        let pixels = frame
            .pixels
            .iter()
            .map(|pixel| lookup.get(pixel).copied().ok_or("missing GIF palette entry"))
            .collect::<Result<Vec<_>, _>>()?;
        encoder
            .write_frame(&Frame {
                width: frame.width,
                height: frame.height,
                delay,
                dispose: DisposalMethod::Background,
                buffer: pixels.into(),
                ..Frame::default()
            })
            .map_err(|error| format!("GIF frame: {error}"))?;
    }
    let bytes = encoder.into_inner().map_err(|error| format!("GIF trailer: {error}"))?;
    verify(&bytes, samples)?;
    Ok(bytes)
}

/// Decode the GIF `bytes` as RGBA, matching each 50 ms interval to its original RGB frame in `samples`.
/// Return success after the last interval with no surplus samples.
///
/// The decoder must consume an end code even if it occupies a separate GIF data block. See
/// [`gif_end_code_in_a_separate_sub_block`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/gallery/tests.rs).
///
/// # Errors
/// Reject codec failures, finite loops, transparency, offsets, altered pixels, invalid delays and missing or extra
/// time.
pub(super) fn verify(
    bytes: &[u8],
    samples: &[Image],
) -> Result<(), String> {
    let first = samples.first().ok_or("no reference frames")?;
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let mut decoder = options.read_info(bytes).map_err(|error| format!("read GIF: {error}"))?;
    if decoder.width() != first.width || decoder.height() != first.height || decoder.repeat() != Repeat::Infinite {
        return Err("GIF geometry or loop mismatch".into());
    }
    let mut remaining = samples.iter().enumerate();
    let mut rgba = vec![[0; 4]; first.pixels.len()];
    while let Some(frame) = decoder
        .next_frame_info()
        .map_err(|error| format!("decode GIF: {error}"))?
    {
        if frame.left != 0
            || frame.top != 0
            || frame.width != first.width
            || frame.height != first.height
            || frame.transparent.is_some()
            || frame.needs_user_input
            || frame.dispose != DisposalMethod::Background
        {
            return Err("expected opaque full-frame GIF with background disposal".into());
        }
        if frame.delay == 0 || !frame.delay.is_multiple_of(SAMPLE_CS) {
            return Err(format!("invalid GIF delay of {} centiseconds", frame.delay));
        }
        let delay = frame.delay;
        // The decoder can leave invalid palette indices untouched. Transparent sentinels must
        // never compare equal to a valid source pixel, including a pixel from the previous frame.
        rgba.fill([0; 4]);
        decoder
            .read_into_buffer(rgba.as_flattened_mut())
            .map_err(|error| format!("decode GIF pixels: {error}"))?;
        // The LZW end code may start in a new sub-block after the last pixel. Read through
        // DataEnd with an output buffer so the decoder checks that code and rejects surplus pixels.
        if decoder
            .fill_buffer(&mut [0; 4])
            .map_err(|error| format!("GIF frame end: {error}"))?
        {
            return Err("surplus GIF pixels".into());
        }
        for _elapsed in (0..delay).step_by(usize::from(SAMPLE_CS)) {
            let (index, sample) = remaining.next().ok_or("excess GIF timeline")?;
            let expected = sample.pixels.iter().map(|&[red, green, blue]| [red, green, blue, 255]);
            if rgba.iter().copied().ne(expected) {
                return Err(format!("GIF RGB mismatch at sample {index}"));
            }
        }
    }
    if remaining.next().is_some() {
        return Err("incomplete GIF timeline".into());
    }
    Ok(())
}
