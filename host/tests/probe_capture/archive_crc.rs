//! Repair the outer capture checksums after intentional changes to the archive body.
use dashboard_core::discovery::capture_store;

use super::checks::Checked as _;

/// Recomputes the body CRC before the header CRC in mutated capture `bytes`.
///
/// # Errors
/// Returns an error before writing if the 24-byte header is incomplete.
pub(crate) fn fix_crc(bytes: &mut [u8]) -> Result<(), String> {
    let body_crc = capture_store::crc32(bytes.get(24..).checked()?);
    bytes
        .get_mut(16..20)
        .checked()?
        .copy_from_slice(&body_crc.to_le_bytes());
    let header_crc = capture_store::crc32(bytes.get(..20).checked()?);
    bytes
        .get_mut(20..24)
        .checked()?
        .copy_from_slice(&header_crc.to_le_bytes());
    Ok(())
}
