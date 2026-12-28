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
//! Independent `GIF89a` LZW fixtures test the locked decoder through public conversion.
#[path = "../../dashboard-config/tests/support/mod.rs"]
/// Shared checks.
pub mod support;
#[cfg(test)]
mod tests {
    //! Keep setup errors and assertion failures tied to their call sites.
    use dashboard_config::startup_asset::Asset;
    use dashboard_startup_tools::{ConvertError, Options, SourceKind, convert};

    use super::support::{Checked as _, check, check_eq};

    /// Return a one-pixel GIF with supplied LZW `codes` in one bounded data sub-block.
    ///
    /// The fixed header declares a two-color palette and minimum code size 2.
    /// Codes are packed least-significant-bit first per the GIF specification, Appendix F.
    ///
    /// The valid 44 01 code pair in [`missing_end_code_and_wrong_pixel_count_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/gif_lzw.rs)
    /// decodes one black pixel.
    ///
    /// # Errors
    /// Returns a diagnostic for a block longer than 255 bytes.
    fn image(codes: &[u8]) -> Result<Vec<u8>, String> {
        let mut source =
            b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02"
                .to_vec();
        source.push(u8::try_from(codes.len()).checked()?);
        source.extend_from_slice(codes);
        source.extend_from_slice(&[0, 0x3B]);
        Ok(source)
    }

    #[test]
    /// Structural preflight alone cannot reject these intact containers: conversion
    /// must require the LZW end code and exactly the declared number of pixels.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn missing_end_code_and_wrong_pixel_count_are_rejected() -> Result<(), String> {
        let options = Options {
            kind: SourceKind::Gif,
            ..Options::default()
        };
        // Three-bit codes [clear4, pixel0, end5] yield one black pixel.
        let valid = convert(&image(&[0x44, 0x01])?, &options).checked()?;
        let asset = Asset::parse(&valid.asset).checked()?;
        let mut row = [0xFF; 640];
        check!(asset.frame(0).checked()?.rows().next(&mut row).checked()?);
        check!(row.iter().all(|byte| *byte == 0));
        for codes in [
            &[0x04][..],       // clear4,pixel0; missing end5.
            &[0x2C][..],       // clear4,end5; no pixel.
            &[0x44, 0x0A][..], // clear4,pixel0,pixel1,end5; one excess pixel.
        ] {
            check_eq!(convert(&image(codes)?, &options).err(), Some(ConvertError::Decode));
        }
        Ok(())
    }
}
