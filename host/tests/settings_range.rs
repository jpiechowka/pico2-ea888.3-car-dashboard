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
//! Settings flash address admission against its exact reserved two-sector window.
#[cfg(test)]
mod tests {
    //! Settings flash address admission against its exact reserved two-sector window.
    use dashboard_host_validation::settings::region::{BASE, Range};

    /// Exhausts every journal offset for read/program/erase and rejects empty, overflow and escaping ranges.
    ///
    /// # Panics
    /// Panics if a byte range escapes the journal or an alignment boundary changes.
    #[test]
    fn every_journal_byte_is_confined_and_program_erase_alignment_is_checked() {
        for offset in 0..=8192 {
            let candidate = Range::read(offset, 1);
            assert_eq!(candidate.is_some(), offset < 8192);
            if let Some(range) = candidate {
                assert_eq!((range.start(), range.end()), (BASE + offset, BASE + offset + 1));
            }
            assert_eq!(
                Range::program(offset).is_some(),
                offset <= 7936 && offset.is_multiple_of(256)
            );
            assert_eq!(Range::erase(offset).is_some(), offset == 0 || offset == 4096);
        }
        assert_eq!(Range::read(0, 8192).map(|range| range.end()), Some(0x20_0000));
        for (offset, len) in [(0, 0), (8192, 0), (0, 8193), (u32::MAX, 1), (1, usize::MAX)] {
            assert!(Range::read(offset, len).is_none());
        }
        assert!(Range::program(u32::MAX).is_none());
        assert!(Range::erase(u32::MAX).is_none());
    }
}
