//! Pure admission for `RP235x` page programs. No pointers are dereferenced.
//!
//! Only the lower 512 KiB of SRAM are admitted. Aliases and scratch banks are excluded.

/// Flash program-page size in bytes, shared with the public HAL constant.
pub(crate) const PAGE_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Rejected input geometry before flash exclusion; the caller maps to HAL errors.
pub(crate) enum RamWriteError {
    /// Empty input or source extent outside the admitted SRAM range, including overflow.
    OutOfBounds,
    /// Flash offset or nonzero input length is not a whole program-page multiple.
    Unaligned,
}

/// Returns success for whole pages at flash byte `offset` sourced from `length` bytes at SRAM `address`.
///
/// The caller checks flash capacity and derives both source arguments from a live slice.
/// Byte alignment suffices for the source.
///
/// # Errors
/// Empty input gives `OutOfBounds` before alignment checks. Invalid page geometry
/// gives `Unaligned`, then overflow or data outside `[0x20000000,0x20080000)` gives `OutOfBounds`.
pub(crate) fn check_ram_write(
    offset: u32,
    length: usize,
    address: usize,
) -> Result<(), RamWriteError> {
    if length == 0 {
        return Err(RamWriteError::OutOfBounds);
    }
    if !usize::try_from(offset).is_ok_and(|value| value.is_multiple_of(PAGE_BYTES))
        || !length.is_multiple_of(PAGE_BYTES)
    {
        return Err(RamWriteError::Unaligned);
    }
    if !(0x2000_0000..0x2008_0000).contains(&address) || address.checked_add(length).is_none_or(|end| end > 0x2008_0000)
    {
        return Err(RamWriteError::OutOfBounds);
    }
    Ok(())
}
