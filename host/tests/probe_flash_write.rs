#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Production RAM-write admission boundaries; no forged slices, MMIO or flash operations.

#[path = "../../firmware/vendor/embassy-rp/src/flash_write.rs"]
pub mod flash_write;

#[cfg(test)]
mod tests {
    //! Exercise the check with simulated addresses and byte counts only.
    use super::flash_write::{PAGE_BYTES, RamWriteError, check_ram_write};

    /// Complete pages and multipage inputs fit the intentionally narrower lower 512 KiB SRAM range.
    ///
    /// # Panics
    /// Panics if a complete page within the SRAM window is rejected.
    #[test]
    fn full_pages_require_complete_source_range_but_not_source_alignment() {
        for (offset, length, address) in [
            (0, PAGE_BYTES, 0x2000_0000),
            (256, PAGE_BYTES, 0x2000_0001),
            (0x1F_FF00, PAGE_BYTES, 0x2007_FF00),
            (0, 8192, 0x2007_E000),
            (0, 0x80000, 0x2000_0000),
        ] {
            assert_eq!(check_ram_write(offset, length, address), Ok(()));
        }
    }

    /// Empty, flash-backed, peripheral, upper-bank, crossing and overflowing source extents reject.
    ///
    /// # Panics
    /// Panics if a source outside SRAM is accepted or misclassified.
    #[test]
    fn invalid_source_ranges_and_empty_writes_are_rejected() {
        for (length, address) in [
            (0, 0x2000_0000),
            (PAGE_BYTES, 0x1000_0000),
            (PAGE_BYTES, 0x1FFF_FFFF),
            (PAGE_BYTES, 0x2007_FF01),
            (PAGE_BYTES, 0x2008_0000),
            (PAGE_BYTES, 0x4000_0000),
            (PAGE_BYTES, usize::MAX - 255),
            (0x80100, 0x2000_0000),
            (usize::MAX & !(PAGE_BYTES - 1), 0x2000_0000),
        ] {
            assert_eq!(check_ram_write(0, length, address), Err(RamWriteError::OutOfBounds));
        }
    }

    /// Partial pages or unaligned destination offsets never reach the no-padding path.
    ///
    /// # Panics
    /// Panics if an incomplete page or unaligned destination reaches the write path.
    #[test]
    fn destination_alignment_and_partial_lengths_are_rejected() {
        for offset in [1, 255, 257, u32::MAX] {
            assert_eq!(
                check_ram_write(offset, PAGE_BYTES, 0x2000_0000),
                Err(RamWriteError::Unaligned)
            );
        }
        for length in [1, 255, 257, 8191, usize::MAX] {
            assert_eq!(check_ram_write(0, length, 0x2000_0000), Err(RamWriteError::Unaligned));
        }
    }
}
