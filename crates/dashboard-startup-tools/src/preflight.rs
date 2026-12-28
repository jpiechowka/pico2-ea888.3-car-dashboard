//! Validate image framing, dimensions, checksums and cumulative work before decoding.
//!
//! The decoder still checks compressed pixels. A failed parse publishes no partial metadata.

use dashboard_config::startup_asset::crc32;

use crate::{
    ConvertError,
    Dimensions,
    GifInfo,
    MAX_DECODED_PIXELS,
    MAX_PIXELS,
    MAX_SIDE,
    MAX_SOURCE_FRAMES,
    MAX_SOURCE_MS,
};

/// Return the admitted `width` and `height` in pixels and their product.
///
/// The 4096 by 256 boundary and the next row are exercised by
/// [`malformed_gif_extents_stop_before_decoding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Rejects empty, oversized or unrepresentable source dimensions before allocation.
fn dimensions(
    width: u32,
    height: u32,
) -> Result<Dimensions, ConvertError> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(ConvertError::Dimensions);
    }
    let pixels = width
        .checked_mul(height)
        .and_then(|area| usize::try_from(area).ok())
        .filter(|area| *area <= MAX_PIXELS)
        .ok_or(ConvertError::Dimensions)?;
    Ok(Dimensions { width, height, pixels })
}

/// Consume the next `N` bytes of `input` as one fixed-size field.
///
/// A partial GIF descriptor fails in [`truncation_trailing_crc_and_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Truncation returns `Malformed` without advancing the remaining slice.
fn read<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], ConvertError> {
    let (field, rest) = input.split_first_chunk().ok_or(ConvertError::Malformed)?;
    *input = rest;
    Ok(*field)
}

/// Consume a variable-sized prefix of `length` bytes from `input`.
///
/// A 255-byte comment with only five bytes available fails in
/// [`gif_comments_and_loop_extensions_preserve_frames`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Truncation returns `Malformed` without advancing the remaining slice.
fn skip(
    input: &mut &[u8],
    length: usize,
) -> Result<(), ConvertError> {
    *input = input.get(length..).ok_or(ConvertError::Malformed)?;
    Ok(())
}

/// Read one PNG chunk from `input` and return its four-byte name and payload.
///
/// A length of `u32::MAX` fails without allocation in
/// [`png_chunk_limit_includes_header_and_trailer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/src/preflight.rs).
///
/// # Errors
///
/// Invalid lengths, truncation or a checksum mismatch return `Malformed`. An
/// error after reading the length can leave the cursor inside the rejected chunk.
fn chunk<'source>(input: &mut &'source [u8]) -> Result<([u8; 4], &'source [u8]), ConvertError> {
    let length = usize::try_from(u32::from_be_bytes(read(input)?)).map_err(|_overflow| ConvertError::Malformed)?;
    let checked = length.checked_add(4).ok_or(ConvertError::Malformed)?;
    let (body, rest) = input.split_at_checked(checked).ok_or(ConvertError::Malformed)?;
    *input = rest;
    if u32::from_be_bytes(read(input)?) != crc32(body) {
        return Err(ConvertError::Malformed);
    }
    let (kind, payload) = body.split_first_chunk().ok_or(ConvertError::Malformed)?;
    Ok((*kind, payload))
}

impl TryFrom<&[u8]> for Dimensions {
    /// Admission category for a rejected PNG container.
    type Error = ConvertError;

    /// Return the checked PNG canvas in `source`, bounded by the caller's source byte limit.
    ///
    /// A final trailer can consume the last chunk slot, as verified by
    /// [`png_chunk_limit_includes_header_and_trailer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/src/preflight.rs).
    ///
    /// # Errors
    ///
    /// Requires the signature, a single leading IHDR, at most 65,536 CRC-correct chunks,
    /// and an empty final IEND. Rejects APNG controls and oversized dimensions.
    fn try_from(source: &[u8]) -> Result<Self, ConvertError> {
        let mut input = source
            .strip_prefix(b"\x89PNG\r\n\x1a\n")
            .ok_or(ConvertError::Malformed)?;
        let (kind, mut header) = chunk(&mut input)?;
        if kind != *b"IHDR" || header.len() != 13 {
            return Err(ConvertError::Malformed);
        }
        let width = u32::from_be_bytes(read(&mut header)?);
        let height = u32::from_be_bytes(read(&mut header)?);
        let canvas = dimensions(width, height)?;
        // The leading IHDR already consumed one slot.
        for _ in 1_u32..0x0001_0000 {
            let (name, payload) = chunk(&mut input)?;
            match &name {
                b"acTL" | b"fcTL" | b"fdAT" => return Err(ConvertError::Unsupported),
                b"IEND" if payload.is_empty() && input.is_empty() => return Ok(canvas),
                b"IEND" | b"IHDR" => return Err(ConvertError::Malformed),
                _ => {}
            }
        }
        Err(ConvertError::Malformed)
    }
}
/// Consume the GIF color table described by `flags` at the start of `input`, if present.
///
/// A 256-entry palette cannot fit in 767 bytes, as checked by
/// [`malformed_gif_extents_stop_before_decoding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// A truncated global or local palette returns `Malformed`.
fn palette(
    input: &mut &[u8],
    flags: u8,
) -> Result<(), ConvertError> {
    if flags & 0x80 != 0 {
        // RGB triples, two through 256 entries selected by the low three bits.
        skip(input, 6_usize << (flags & 7))?;
    }
    Ok(())
}

/// Consume GIF data sub-blocks in `input` through the first zero-length block.
///
/// Two comment blocks end before the image descriptor in
/// [`gif_comments_and_loop_extensions_preserve_frames`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Truncation returns `Malformed`. Earlier sub-blocks remain consumed.
fn blocks(input: &mut &[u8]) -> Result<(), ConvertError> {
    loop {
        let [length] = read(input)?;
        if length == 0 {
            return Ok(());
        }
        skip(input, usize::from(length))?;
    }
}

/// Consume one extension from `input`. Return success after updating `delay`
/// in milliseconds for a graphics control block or skipping permitted metadata.
///
/// Preserve an explicit zero for counting in [`gif_zero_delay_and_missing_control_are_distinct_metadata`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
///
/// # Errors
///
/// Rejects duplicate controls, reserved bits and truncation. Unsupported user-input,
/// disposal and application controls fail explicitly. A failure can consume part of the block.
fn extension(
    input: &mut &[u8],
    delay: &mut Option<u32>,
) -> Result<(), ConvertError> {
    match read(input)? {
        [0xF9] => {
            if delay.is_some() {
                return Err(ConvertError::Malformed);
            }
            let [4, flags, lo, hi, _, 0] = read(input)? else {
                return Err(ConvertError::Malformed);
            };
            if flags & 0xE0 != 0 {
                return Err(ConvertError::Malformed);
            }
            if (flags >> 2) & 7 > 3 || flags & 2 != 0 {
                return Err(ConvertError::Unsupported);
            }
            *delay = Some(u32::from(u16::from_le_bytes([lo, hi])) * 10);
            Ok(())
        }
        [0xFE] => blocks(input),
        [0xFF] => {
            let [length] = read(input)?;
            let (app, rest) = input
                .split_at_checked(usize::from(length))
                .ok_or(ConvertError::Malformed)?;
            *input = rest;
            if app != b"NETSCAPE2.0" && app != b"ANIMEXTS1.0" {
                return Err(ConvertError::Unsupported);
            }
            let [3, 1, _, _, 0] = read(input)? else {
                return Err(ConvertError::Malformed);
            };
            Ok(())
        }
        _ => Err(ConvertError::Unsupported),
    }
}

impl TryFrom<&[u8]> for GifInfo {
    /// Admission category for a rejected GIF container.
    type Error = ConvertError;

    /// Return the canvas and bounded timeline of the `GIF87a` or `GIF89a` stream in `source`.
    ///
    /// A zero delay and an omitted control each yield 100 ms in
    /// [`gif_zero_delay_and_missing_control_are_distinct_metadata`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Rejects invalid control blocks, dangling controls, empty timelines, out-of-bounds
    /// rectangles, excessive frame counts, decoded area or duration, and bytes after the trailer.
    /// The decoder separately verifies LZW data and palette indices.
    fn try_from(mut source: &[u8]) -> Result<Self, ConvertError> {
        if !matches!(&read(&mut source)?, b"GIF87a" | b"GIF89a") {
            return Err(ConvertError::Malformed);
        }
        let [x0, x1, y0, y1, flags, _, _] = read(&mut source)?;
        let width = u32::from(u16::from_le_bytes([x0, x1]));
        let height = u32::from(u16::from_le_bytes([y0, y1]));
        let canvas = dimensions(width, height)?;
        palette(&mut source, flags)?;
        let mut durations = Vec::new();
        let mut total = 0_u32;
        let mut area = 0_usize;
        let mut delay = None;
        let mut zero = 0_u16;
        loop {
            match read(&mut source)? {
                [0x3B] if source.is_empty() && !durations.is_empty() && delay.is_none() => {
                    return Ok(Self {
                        canvas,
                        durations,
                        total,
                        zero,
                    });
                }
                [0x21] => extension(&mut source, &mut delay)?,
                [0x2C] => {
                    let [left0, left1, top0, top1, w0, w1, h0, h1, local] = read(&mut source)?;
                    let left = u32::from(u16::from_le_bytes([left0, left1]));
                    let top = u32::from(u16::from_le_bytes([top0, top1]));
                    let frame = dimensions(
                        u32::from(u16::from_le_bytes([w0, w1])),
                        u32::from(u16::from_le_bytes([h0, h1])),
                    )?;
                    if left.checked_add(frame.width).is_none_or(|right| right > width)
                        || top.checked_add(frame.height).is_none_or(|bottom| bottom > height)
                        || local & 0x18 != 0
                    {
                        return Err(ConvertError::Malformed);
                    }
                    area = area
                        .checked_add(frame.pixels)
                        .filter(|sum| *sum <= MAX_DECODED_PIXELS)
                        .ok_or(ConvertError::Frames)?;
                    if durations.len() >= MAX_SOURCE_FRAMES {
                        return Err(ConvertError::Frames);
                    }
                    let millis = match delay.take() {
                        Some(0) => {
                            zero = zero.checked_add(1).ok_or(ConvertError::Frames)?;
                            100
                        }
                        Some(value) => value,
                        None => 100,
                    };
                    total = total
                        .checked_add(millis)
                        .filter(|sum| *sum <= MAX_SOURCE_MS)
                        .ok_or(ConvertError::Timeline)?;
                    durations.push(millis);
                    palette(&mut source, local)?;
                    let [2..=8] = read(&mut source)? else {
                        return Err(ConvertError::Malformed);
                    };
                    blocks(&mut source)?;
                }
                _ => return Err(ConvertError::Malformed),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    //! Isolate admission limits from decoder-specific image-data requirements.
    use dashboard_config::startup_asset::crc32;

    use super::{ConvertError, Dimensions, GifInfo};

    /// Validate the PNG chunk quota including IHDR and IEND before any decoding.
    ///
    /// # Panics
    ///
    /// Panics if the final allowed chunk is rejected, the next is accepted,
    /// or oversized lengths and APNG controls are misclassified.
    #[test]
    fn png_chunk_limit_includes_header_and_trailer() {
        let mut source = b"\x89PNG\r\n\x1a\n\0\0\0\x0d".to_vec();
        let header = b"IHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
        source.extend_from_slice(header);
        source.extend_from_slice(&crc32(header).to_be_bytes());
        let mut unsupported = source.clone();
        unsupported.extend_from_slice(b"\0\0\0\0acTL");
        unsupported.extend_from_slice(&crc32(b"acTL").to_be_bytes());
        assert_eq!(
            Dimensions::try_from(unsupported.as_slice()).err(),
            Some(ConvertError::Unsupported),
            "animated PNG"
        );
        let mut overflow = source.clone();
        overflow.extend_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(
            Dimensions::try_from(overflow.as_slice()).err(),
            Some(ConvertError::Malformed),
            "oversized chunk length"
        );

        // A structurally admitted container still needs image data to decode.
        let ancillary = b"\0\0\0\0teSt";
        let checksum = crc32(b"teSt").to_be_bytes();
        for _ in 0_u32..0xFFFE {
            source.extend_from_slice(ancillary);
            source.extend_from_slice(&checksum);
        }
        let trailer = b"\0\0\0\0IEND\xaeB`\x82";
        let mut last_legal = source.clone();
        last_legal.extend_from_slice(trailer);
        assert_eq!(
            Dimensions::try_from(last_legal.as_slice()).map(|canvas| canvas.pixels),
            Ok(1),
            "65,536 chunks"
        );
        source.extend_from_slice(ancillary);
        source.extend_from_slice(&checksum);
        source.extend_from_slice(trailer);
        assert_eq!(
            Dimensions::try_from(source.as_slice()).err(),
            Some(ConvertError::Malformed),
            "65,537 chunks"
        );
    }

    /// Return a synthetic preflight stream for a 1000 × 1000 canvas and
    /// `frames` full-screen descriptors, each lasting `delay` centiseconds.
    /// The blocks deliberately omit compressed pixels to isolate admission.
    fn gif_descriptors(
        frames: u16,
        delay: u16,
    ) -> Vec<u8> {
        let mut bytes = b"GIF89a\xe8\x03\xe8\x03\0\0\0".to_vec();
        for _ in 0..frames {
            bytes.extend_from_slice(b"!\xf9\x04\0");
            bytes.extend_from_slice(&delay.to_le_bytes());
            bytes.extend_from_slice(b"\0\0,\0\0\0\0\xe8\x03\xe8\x03\0\x02\0");
        }
        bytes.push(0x3B);
        bytes
    }

    /// Exactly 32 million frame pixels and 60,000 ms remain valid independently.
    ///
    /// # Panics
    ///
    /// Panics if preflight accepts the next rectangle or delay, or miscounts the boundary.
    #[test]
    fn gif_area_and_time_caps() {
        for (count, delay, expected) in [
            (32, 1, Ok(320)),
            (33, 1, Err(ConvertError::Frames)),
            (1, 6000, Ok(60_000)),
            (1, 6001, Err(ConvertError::Timeline)),
        ] {
            let bytes = gif_descriptors(count, delay);
            assert_eq!(
                GifInfo::try_from(bytes.as_slice()).map(|info| info.total),
                expected,
                "{count} frames at {delay} cs"
            );
        }
    }
}
