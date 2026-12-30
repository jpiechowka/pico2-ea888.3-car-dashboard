//! Deterministic maximum-size valid EASA fixture; generated outside timed work.
extern crate alloc;
use dashboard_config::startup_asset::{
    Asset,
    ENTRY_BYTES,
    FRAME_BYTES,
    HEADER_BYTES,
    HEIGHT,
    MAGIC,
    MAX_ASSET_BYTES,
    VERSION,
    WIDTH,
    asset_crc32,
    crc32,
};
use dashboard_config_tools::project;

use self::alloc::sync::Arc;
use crate::fixture_checks::{Checked as _, check_eq};

/// Build the last frame with 15,844 four-byte packets, none crossing a scanline.
///
/// # Errors
/// Returns an error if the scanline width no longer fits the packet encoding.
fn compressed_frame() -> Result<Vec<u8>, String> {
    let width = u16::try_from(WIDTH).checked()?;
    let mut compressed = Vec::new();
    for row in 0..HEIGHT {
        let singletons = if row < 4 { 66_u16 } else { 65 };
        for packet in 0..=singletons {
            let count = if packet == singletons {
                width.checked_sub(singletons).checked()?
            } else {
                1
            };
            compressed.extend_from_slice(&(0x8000 | count.checked_sub(1).checked()?).to_le_bytes());
            compressed.extend_from_slice(&packet.to_be_bytes());
        }
    }
    Ok(compressed)
}

/// Encode four frames at 50 ms intervals and check the full asset before externalization.
///
/// # Errors
/// Returns unrepresentable offsets, invalid checksums, size drift or rejected frame data.
fn encoded_asset() -> Result<Vec<u8>, String> {
    let frames = [
        vec![0x12; FRAME_BYTES],
        vec![0x34; FRAME_BYTES],
        vec![0x56; FRAME_BYTES],
        compressed_frame()?,
    ];
    let mut bytes = vec![0; HEADER_BYTES + ENTRY_BYTES * 4];
    bytes.get_mut(..8).checked()?.copy_from_slice(MAGIC);
    bytes.get_mut(8..10).checked()?.copy_from_slice(&VERSION.to_le_bytes());
    bytes
        .get_mut(10..12)
        .checked()?
        .copy_from_slice(&u16::try_from(HEADER_BYTES).checked()?.to_le_bytes());
    bytes
        .get_mut(12..16)
        .checked()?
        .copy_from_slice(&u32::try_from(MAX_ASSET_BYTES).checked()?.to_le_bytes());
    bytes
        .get_mut(16..18)
        .checked()?
        .copy_from_slice(&u16::try_from(WIDTH).checked()?.to_le_bytes());
    bytes
        .get_mut(18..20)
        .checked()?
        .copy_from_slice(&u16::try_from(HEIGHT).checked()?.to_le_bytes());
    bytes.get_mut(20..22).checked()?.copy_from_slice(&4_u16.to_le_bytes());
    bytes.get_mut(24..28).checked()?.copy_from_slice(&200_u32.to_le_bytes());
    for (index, (payload, end_ms)) in frames.into_iter().zip([50_u32, 100, 150, 200]).enumerate() {
        let offset = u32::try_from(bytes.len()).checked()?;
        let entry = bytes
            .get_mut(HEADER_BYTES..)
            .checked()?
            .as_chunks_mut::<ENTRY_BYTES>()
            .0
            .get_mut(index)
            .checked()?;
        entry.get_mut(..4).checked()?.copy_from_slice(&end_ms.to_le_bytes());
        entry.get_mut(4..8).checked()?.copy_from_slice(&offset.to_le_bytes());
        entry
            .get_mut(8..12)
            .checked()?
            .copy_from_slice(&u32::try_from(payload.len()).checked()?.to_le_bytes());
        entry
            .get_mut(12..16)
            .checked()?
            .copy_from_slice(&crc32(&payload).to_le_bytes());
        *entry.get_mut(16).checked()? = u8::from(index == 3);
        bytes.extend_from_slice(&payload);
    }
    check_eq!(bytes.len(), MAX_ASSET_BYTES);
    let crc = asset_crc32(&bytes).checked()?;
    bytes.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
    check_eq!(Asset::parse(&bytes).map(Asset::frame_count), Ok(4));
    Ok(bytes)
}

/// Return maximum-size external artwork with recipe `label` and source identity `original_tag`.
///
/// The seven-byte GIF-like source records identity only and cannot be decoded.
///
/// # Errors
/// Returns malformed frame data, recipe rejection or an invalid source reference.
pub(super) fn artwork(
    label: &str,
    original_tag: u8,
) -> Result<Arc<project::Artwork>, String> {
    let bytes = encoded_asset()?;
    let source: Arc<[u8]> = Arc::from([b"GIF89a".as_slice(), &[original_tag]].concat());
    let recipe = project::Recipe {
        geometry: dashboard_config::Geometry::Landscape,
        version: 2,
        converter: project::CONVERTER.into(),
        label: label.into(),
        source_kind: project::SourceKind::Gif,
        source_sha256: project::digest(&source),
        source_length: u32::try_from(source.len()).checked()?,
        original_included: true,
        asset_sha256: project::digest(&bytes),
        fit: project::Fit::Contain,
        matte_rgb: [0; 3],
        sample_fps: 20,
        trim_start_ms: 0,
        trim_end_ms: 200,
        sheet: None,
        gif_background: project::GifBackground::Logical,
    };
    let art = project::Artwork::new(bytes.into(), recipe, Some(Arc::clone(&source))).checked()?;
    Ok(Arc::new(
        art.externalized(Arc::new(
            project::OriginalReference::new(project::digest(&source), source.len()).checked()?,
        ))
        .checked()?,
    ))
}
