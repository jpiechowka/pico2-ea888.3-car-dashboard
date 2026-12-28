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
//! Independent EASA fixtures covering structural, checksum, row and ownership admission.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;
#[cfg(feature = "json")]
extern crate alloc;

#[cfg(test)]
mod tests {
    //! Independent EASA fixtures covering structural, checksum, row and ownership admission.
    use dashboard_config::startup_asset::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};
    /// Return a one-frame v1 landscape fixture; `rle` chooses repeated red rows versus raw black pixels.
    ///
    /// # Errors
    ///
    /// Propagate a size or checksum error from the landscape fixture builder.
    fn asset(rle: bool) -> Result<Vec<u8>, String> { asset_in(rle, 320, 240, 1) }

    /// Return a checksummed one-frame fixture for `width`, `height` and `version`; `rle` selects row encoding. Requires
    /// nonzero width for RLE.
    ///
    /// # Errors
    ///
    /// Reject a zero run width, oversized payload, missing header slot or checksum failure.
    fn asset_in(
        rle: bool,
        width: u16,
        height: u16,
        version: u16,
    ) -> Result<Vec<u8>, String> {
        let payload = if rle {
            let mut packed = Vec::new();
            for _ in 0..height {
                packed.extend_from_slice(&(0x8000 | width.checked_sub(1).checked()?).to_le_bytes());
                packed.extend_from_slice(&[0xF8, 0]);
            }
            packed
        } else {
            vec![0; FRAME_BYTES]
        };
        let mut bytes = vec![0_u8; 52];
        bytes.get_mut(..8).checked()?.copy_from_slice(MAGIC);
        bytes.get_mut(8..10).checked()?.copy_from_slice(&version.to_le_bytes());
        bytes.get_mut(10..12).checked()?.copy_from_slice(&32_u16.to_le_bytes());
        bytes.get_mut(16..18).checked()?.copy_from_slice(&width.to_le_bytes());
        bytes.get_mut(18..20).checked()?.copy_from_slice(&height.to_le_bytes());
        bytes.get_mut(20..22).checked()?.copy_from_slice(&1_u16.to_le_bytes());
        bytes.get_mut(24..28).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        bytes.get_mut(32..36).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        bytes.get_mut(36..40).checked()?.copy_from_slice(&52_u32.to_le_bytes());
        bytes
            .get_mut(40..44)
            .checked()?
            .copy_from_slice(&u32::try_from(payload.len()).checked()?.to_le_bytes());
        bytes
            .get_mut(44..48)
            .checked()?
            .copy_from_slice(&crc32(&payload).to_le_bytes());
        *bytes.get_mut(48).checked()? = u8::from(rle);
        bytes.extend(payload);
        let size = u32::try_from(bytes.len()).checked()?;
        bytes.get_mut(12..16).checked()?.copy_from_slice(&size.to_le_bytes());
        let crc = asset_crc32(&bytes).checked()?;
        bytes.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        Ok(bytes)
    }
    #[test]
    /// Known CRC, synchronous/incremental admission and row traversal agree for raw and repeated-row fixtures.
    ///
    /// # Errors
    ///
    /// Returns an error for golden-byte drift, a wrong CRC, lost rows or incorrect incremental progress.
    fn raw_rle_and_incremental_admission_agree() -> Result<(), String> {
        check_eq!(crc32(b"123456789"), 0xCBF4_3926);
        check_eq!(
            asset(true)?.as_slice(),
            include_bytes!("fixtures/red-landscape-v1.easa"),
            "the doctest fixture matches the independently assembled one-frame sample"
        );
        for rle in [false, true] {
            let bytes = asset(rle)?;
            let admitted = Asset::parse(&bytes).checked()?;
            check_eq!(admitted.frame_count(), 1);
            let mut validator = Validator::new(&bytes).checked()?;
            let mut calls = 0_u16;
            while !validator.step().checked()? {
                calls = calls.checked_add(1).checked()?;
                check!(calls < 1000);
            }
            check!(calls > 1);
            check_eq!(validator.finish().checked()?.cycle_ms(), 100);
            let mut rows = admitted.frame_at(u64::MAX, true, false).rows();
            let mut row = [0_u8; 640];
            for _ in 0_u16..240 {
                check!(rows.next(&mut row).checked()?);
                if rle {
                    check_eq!(row.get(..2).checked()?, &[0xF8, 0]);
                }
            }
            check!(!rows.next(&mut row).checked()?);
        }
        Ok(())
    }
    #[test]
    /// Every truncated prefix and targeted corrupted structure/pixel packet rejects, including repaired checksums.
    ///
    /// # Errors
    ///
    /// Returns an error for an admitted corrupt prefix or missing pixel rejection after checksum repair.
    fn corrupt_and_truncated_assets_never_admit() -> Result<(), String> {
        let bytes = asset(true)?;
        for length in 0..bytes.len() {
            check!(Asset::parse(bytes.get(..length).checked()?).is_err());
        }
        for index in [0, 8, 12, 16, 20, 22, 24, 28, 32, 36, 40, 44, 48, 49, 52, 54] {
            let mut bad = bytes.clone();
            *bad.get_mut(index).checked()? ^= 1;
            check!(Asset::parse(&bad).is_err(), "byte {index}");
        }
        let mut bad = bytes;
        bad.get_mut(52..54)
            .checked()?
            .copy_from_slice(&0x8140_u16.to_le_bytes());
        let crc = crc32(bad.get(52..).checked()?);
        bad.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
        refresh_global_crc(&mut bad)?;
        check_eq!(Asset::parse(&bad).rejected()?, AssetError::Pixels);
        Ok(())
    }

    /// Refresh the global checksum of complete `bytes`; rejecting a missing fixed header.
    ///
    /// # Errors
    ///
    /// Returns an error for a missing checksum field or an envelope too short for the CRC calculation.
    fn refresh_global_crc(bytes: &mut [u8]) -> Result<(), String> {
        let crc = asset_crc32(bytes).checked()?;
        bytes.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }

    #[test]
    /// Both supported shapes decode all distinct row/column pixels with the correct stride in raw and RLE modes.
    ///
    /// # Errors
    ///
    /// Returns an error for a geometry, row count or RGB565 mismatch in either orientation or encoding.
    fn portrait_asset_decodes_all_320_rows_with_240_pixel_stride() -> Result<(), String> {
        use dashboard_config::Geometry;
        for rle in [false, true] {
            for geometry in Geometry::ALL {
                let width = geometry.width();
                let height = geometry.height();
                let mut bytes = asset_in(rle, width, height, 2)?;
                if !rle {
                    for (row, scanline) in bytes
                        .get_mut(52..)
                        .checked()?
                        .chunks_exact_mut(usize::from(width) * 2)
                        .enumerate()
                    {
                        let row_base = u16::try_from(row).checked()?.checked_mul(41).checked()?;
                        for (column, pixel) in scanline.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                            let offset = u16::try_from(column).checked()?.checked_mul(13).checked()?;
                            pixel.copy_from_slice(&row_base.checked_add(offset).checked()?.to_be_bytes());
                        }
                    }
                    let crc = crc32(bytes.get(52..).checked()?);
                    bytes.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
                    refresh_global_crc(&mut bytes)?;
                }
                let admitted = Asset::parse(&bytes)
                    .checked()
                    .map_err(|error| format!("v2 asset: {error}"))?;
                check_eq!(admitted.geometry(), geometry);
                let frame = admitted.frame(0).checked()?;
                check_eq!(frame.geometry(), geometry);
                let mut rows = frame.rows();
                let mut output = vec![0_u8; usize::from(width) * 2];
                for row in 0..height {
                    check!(rows.next(&mut output).checked()?);
                    for (column, pixel) in output.as_chunks::<2>().0.iter().enumerate() {
                        let expected = if rle {
                            0xF800
                        } else {
                            u16::try_from(usize::from(row) * 41 + column * 13).checked()?
                        };
                        check_eq!(u16::from_be_bytes(*pixel), expected);
                    }
                }
                check!(!rows.next(&mut output).checked()?);
            }
        }
        Ok(())
    }

    #[test]
    /// A global checksum failure remains latched through repeated step and finish attempts.
    ///
    /// # Errors
    ///
    /// Returns an error for an unexpected checksum result or a successful retry after the first rejection.
    fn checksum_failure_cannot_be_resumed_into_success() -> Result<(), String> {
        let mut bytes = asset(true)?;
        *bytes.get_mut(28).checked()? ^= 1;
        let mut validator = Validator::new(&bytes).checked()?;
        loop {
            match validator.step() {
                Err(AssetError::Crc) => break,
                Ok(false) => {}
                other => return Err(format!("expected global checksum failure, got {other:?}")),
            }
        }
        for _ in 0_u16..400 {
            check_eq!(validator.step(), Err(AssetError::Crc));
            check_eq!(validator.finish().rejected()?, AssetError::Crc);
        }
        Ok(())
    }

    #[test]
    /// Invalid dimensions, oversized row packets and frame-CRC failures reject permanently without bypass on retry.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid geometry acceptance, an oversized run or a changed terminal failure.
    fn portrait_dimensions_rows_and_failed_admission_remain_bounded() -> Result<(), String> {
        for (width, height, version) in [
            (240_u16, 320_u16, 1_u16),
            (320, 320, 2),
            (240, 240, 2),
            (0, 320, 2),
            (u16::MAX, 240, 2),
        ] {
            let mut bytes = asset(false)?;
            bytes.get_mut(8..10).checked()?.copy_from_slice(&version.to_le_bytes());
            bytes.get_mut(16..18).checked()?.copy_from_slice(&width.to_le_bytes());
            bytes.get_mut(18..20).checked()?.copy_from_slice(&height.to_le_bytes());
            refresh_global_crc(&mut bytes)?;
            check_eq!(Asset::parse(&bytes).rejected()?, AssetError::Header);
        }
        for mode in 0_u8..3 {
            let mut bytes = asset_in(true, 240, 320, 2)?;
            match mode {
                0 => *bytes.get_mut(44).checked()? ^= 1, // frame CRC, with a valid global CRC
                1 => {
                    bytes
                        .get_mut(52..54)
                        .checked()?
                        .copy_from_slice(&0x80F0_u16.to_le_bytes());
                } // 241 pixels in a 240-pixel row
                _ => {
                    bytes
                        .get_mut(52..54)
                        .checked()?
                        .copy_from_slice(&0xFFFF_u16.to_le_bytes());
                }
            }
            refresh_global_crc(&mut bytes)?;
            let mut validator = Validator::new(&bytes).checked()?;
            let failure = loop {
                match validator.step() {
                    Ok(false) => {}
                    Ok(true) => return Err(String::from("invalid asset admitted")),
                    Err(error) => break error,
                }
            };
            for _ in 0_u16..400 {
                check_eq!(validator.step(), Err(failure));
                check_eq!(validator.finish().rejected()?, failure);
            }
        }
        Ok(())
    }

    #[test]
    /// Repaired global checksums cannot hide invalid header/table limits, encodings, offsets or frame CRCs.
    ///
    /// # Errors
    ///
    /// Returns an error for the first mutated field offset whose error differs from the expected class.
    fn checksummed_structural_errors_are_rejected_before_pixels() -> Result<(), String> {
        // Repair the envelope checksum so these probe format admission, not CRC rejection.
        let cases: &[(usize, &[u8], AssetError)] = &[
            (8, &3_u16.to_le_bytes(), AssetError::Header),
            (10, &31_u16.to_le_bytes(), AssetError::Header),
            (16, &319_u16.to_le_bytes(), AssetError::Header),
            (18, &241_u16.to_le_bytes(), AssetError::Header),
            (22, &1_u16.to_le_bytes(), AssetError::Header),
            (20, &0_u16.to_le_bytes(), AssetError::Limit),
            (20, &301_u16.to_le_bytes(), AssetError::Limit),
            (24, &33_u32.to_le_bytes(), AssetError::Limit),
            (24, &10001_u32.to_le_bytes(), AssetError::Limit),
            (32, &33_u32.to_le_bytes(), AssetError::Table),
            (32, &99_u32.to_le_bytes(), AssetError::Table),
            (32, &101_u32.to_le_bytes(), AssetError::Table),
            (36, &51_u32.to_le_bytes(), AssetError::Table),
            (36, &53_u32.to_le_bytes(), AssetError::Table),
            (40, &0_u32.to_le_bytes(), AssetError::Table),
            (40, &u32::MAX.to_le_bytes(), AssetError::Table),
            (48, &[2], AssetError::Table),
            (49, &[1], AssetError::Table),
            (50, &[1], AssetError::Table),
            (51, &[1], AssetError::Table),
            (44, &0_u32.to_le_bytes(), AssetError::Crc),
        ];
        for &(offset, replacement, expected) in cases {
            let mut bytes = asset(true)?;
            bytes
                .get_mut(offset..offset.checked_add(replacement.len()).checked()?)
                .checked()?
                .copy_from_slice(replacement);
            refresh_global_crc(&mut bytes)?;
            check_eq!(Asset::parse(&bytes).rejected()?, expected, "offset {offset}");
        }
        Ok(())
    }

    #[test]
    /// Incomplete validators cannot publish; wrong row capacity leaves cursor/output untouched and exhaustion is
    /// stable.
    ///
    /// # Errors
    ///
    /// Returns an error for publication before finalization, cursor movement on failure or a partial row write.
    fn admission_must_finish_and_row_output_must_have_exact_capacity() -> Result<(), String> {
        let bytes = asset(true)?;
        let mut validator = Validator::new(&bytes).checked()?;
        check_eq!(validator.finish().rejected()?, AssetError::Pixels);
        while !validator.step().checked()? {
            check_eq!(validator.finish().rejected()?, AssetError::Pixels);
        }
        check!(validator.step().checked()?);
        let admitted = validator.finish().checked()?;
        check_eq!(admitted.bytes(), bytes);
        check!(admitted.frame(1).is_none());
        check!(admitted.frame(usize::MAX).is_none());
        let mut rows = admitted.frame(0).checked()?.rows();
        for size in [0, WIDTH * 2 - 1, WIDTH * 2 + 1] {
            let mut output = vec![0xA5; size];
            check_eq!(rows.next(&mut output), Err(AssetError::Pixels));
            check_eq!(rows.row(), 0);
            check!(output.iter().all(|byte| *byte == 0xA5));
        }
        let mut output = [0xA5; WIDTH * 2];
        for expected_row in 1..=HEIGHT {
            check!(rows.next(&mut output).checked()?);
            check_eq!(rows.row(), expected_row);
            check!(output.as_chunks::<2>().0.iter().all(|pixel| *pixel == [0xF8, 0]));
        }
        output.fill(0xA5);
        check!(!rows.next(&mut output).checked()?);
        check!(output.iter().all(|byte| *byte == 0xA5));
        Ok(())
    }

    #[test]
    /// Mixed literal/repeat packets reconstruct exact row endpoints and middle pixels across the whole frame.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid mixed packet fixture or a mismatch in any decoded pixel or row count.
    fn mixed_literal_and_repeat_packets_preserve_every_pixel() -> Result<(), String> {
        let mut bytes = asset(true)?;
        bytes.truncate(52);
        let mut expected = [0; WIDTH * 2];
        // A one-pixel literal, a 318-pixel repeat, then another one-pixel literal.
        expected.get_mut(..2).checked()?.copy_from_slice(&[0x07, 0xE0]);
        for pixel in expected.get_mut(2..638).checked()?.as_chunks_mut::<2>().0 {
            pixel.copy_from_slice(&[0x12, 0x34]);
        }
        expected.get_mut(638..).checked()?.copy_from_slice(&[0, 0x1F]);
        for _ in 0..HEIGHT {
            bytes.extend_from_slice(&[0, 0, 0x07, 0xE0, 0x3D, 0x81, 0x12, 0x34, 0, 0, 0, 0x1F]);
        }
        let len = u32::try_from(bytes.len()).checked()?;
        bytes.get_mut(12..16).checked()?.copy_from_slice(&len.to_le_bytes());
        bytes
            .get_mut(40..44)
            .checked()?
            .copy_from_slice(&(len - 52).to_le_bytes());
        let crc = crc32(bytes.get(52..).checked()?);
        bytes.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
        refresh_global_crc(&mut bytes)?;
        let admitted = Asset::parse(&bytes).checked()?;
        let mut rows = admitted.frame(0).checked()?.rows();
        let mut output = [0; WIDTH * 2];
        for _ in 0..HEIGHT {
            check!(rows.next(&mut output).checked()?);
            check_eq!(output, expected);
        }
        check!(!rows.next(&mut output).checked()?);
        Ok(())
    }
    #[cfg(feature = "json")]
    #[test]
    /// Owned assets reject forged/truncated bytes, share immutable Arc storage and survive independent copy-on-write
    /// mutation.
    ///
    /// # Errors
    ///
    /// Returns an error for rejected valid bytes, admitted invalid bytes or lost sharing after alias mutation.
    fn owned_asset_rejects_forged_bytes_and_shares_only_immutable_validated_storage() -> Result<(), String> {
        use alloc::sync::Arc;
        for geometry in dashboard_config::Geometry::ALL {
            let bytes = asset_in(true, geometry.width(), geometry.height(), 2)?;
            for length in 0..bytes.len() {
                check!(OwnedAsset::new(Arc::from(bytes.get(..length).checked()?)).is_err());
            }
            let mut forged = bytes.clone();
            forged
                .get_mut(52..54)
                .checked()?
                .copy_from_slice(&0xFFFF_u16.to_le_bytes());
            let crc = crc32(forged.get(52..).checked()?);
            forged.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
            refresh_global_crc(&mut forged)?;
            check_eq!(OwnedAsset::new(forged.into()).rejected()?, AssetError::Pixels);
            let mut alias: Arc<[u8]> = bytes.clone().into();
            let owned = OwnedAsset::new(Arc::clone(&alias)).checked()?;
            let history = owned.clone();
            check!(Arc::ptr_eq(&alias, &owned.bytes_arc()));
            check!(Arc::ptr_eq(&history.bytes_arc(), &owned.bytes_arc()));
            *Arc::make_mut(&mut alias).first_mut().checked()? ^= 1;
            check!(Asset::parse(&alias).is_err());
            check_eq!(owned.bytes(), bytes);
            check_eq!(history.as_asset().geometry(), geometry);
            check_eq!(
                history.as_asset().frame_at(10000, true, false).payload(),
                bytes.get(52..).checked()?
            );
            drop(owned);
            check_eq!(history.as_asset().cycle_ms(), 100);
        }
        Ok(())
    }
}
