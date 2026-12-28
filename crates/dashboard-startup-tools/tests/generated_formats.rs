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
//! Seeded source/asset corruption checks with deterministic reproduction and guarded row decoding.
#[path = "../../../test-support/generated.rs"]
/// Diagnostic context emitted when a generated case panics.
pub mod generated;
extern crate alloc;
#[path = "../../dashboard-config/tests/support/mod.rs"]
/// Shared checks.
pub mod support;
#[cfg(test)]
mod tests {
    //! Keep setup errors and assertion failures tied to their call sites.
    use alloc::borrow::Cow;
    use std::env::var;

    use dashboard_config::Geometry;
    use dashboard_config::startup_asset::{Asset, Validator, asset_crc32, crc32};
    use dashboard_startup_tools::*;

    use super::generated;
    use super::support::{Checked as _, check, check_eq};

    /// Return a valid one-pixel red fixture: PNG when `kind` is Png, otherwise a 100 ms GIF.
    /// The generated cases use only PNG and GIF.
    ///
    /// The initial controls in [`seeded_source_and_resealed_asset_mutations_preserve_decode_contracts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/generated_formats.rs)
    /// decode an all-red row from either source.
    ///
    /// # Errors
    /// Reports PNG or GIF header and image encoding failures.
    fn source(kind: SourceKind) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        if kind == SourceKind::Png {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .checked()?
                .write_image_data(&[255, 0, 0, 255])
                .checked()?;
        } else {
            let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 255, 0]).checked()?;
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    delay: 10,
                    buffer: Cow::Owned(vec![0]),
                    ..gif::Frame::default()
                })
                .checked()?;
        }
        Ok(bytes)
    }
    /// Return success for consistent admission of `bytes`, sticky rejection and intact row guards.
    /// Accepted assets must finish within 4096 validator steps and decode exactly their native row count.
    ///
    /// The resealed one-bit corruptions in [`seeded_source_and_resealed_asset_mutations_preserve_decode_contracts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/generated_formats.rs)
    /// must give the same acceptance result in both parsers.
    ///
    /// # Errors
    /// Reports divergent results, guard corruption, excess steps or a row decoder failure.
    fn check_asset(bytes: &[u8]) -> Result<(), String> {
        let direct = Asset::parse(bytes);
        let mut incremental = match Validator::new(bytes) {
            Ok(progress) => progress,
            Err(error) => {
                check_eq!(direct.err(), Some(error));
                return Ok(());
            }
        };
        for _ in 0_u16..4096 {
            match incremental.step() {
                Ok(false) => {}
                Ok(true) => {
                    let asset = incremental.finish().checked()?;
                    check_eq!(asset.bytes(), direct.checked()?.bytes());
                    for index in 0..asset.frame_count() {
                        let mut rows = asset.frame(index).checked()?.rows();
                        let width = usize::from(asset.geometry().width()).checked_mul(2).checked()?;
                        let mut guarded = vec![0xA5; width.checked_add(2).checked()?];
                        for _ in 0..asset.geometry().height() {
                            check!(rows.next(guarded.get_mut(1..=width).checked()?).checked()?);
                            check_eq!((*guarded.first().checked()?, *guarded.last().checked()?), (0xA5, 0xA5));
                        }
                        check!(!rows.next(guarded.get_mut(1..=width).checked()?).checked()?);
                    }
                    return Ok(());
                }
                Err(error) => {
                    check_eq!(direct.err(), Some(error));
                    for _ in 0_u8..3 {
                        check_eq!(incremental.step(), Err(error));
                        check_eq!(incremental.finish().err(), Some(error));
                    }
                    return Ok(());
                }
            }
        }
        Err("asset validator exceeded bounded step count".to_owned())
    }

    #[test]
    /// Mutate both source formats and resealed native assets; accepted conversions remain deterministic.
    /// Cases default to 128 per format/geometry; `DASHBOARD_FORMAT_CASES` clamps parsed counts to 1..=2048.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn seeded_source_and_resealed_asset_mutations_preserve_decode_contracts() -> Result<(), String> {
        /// Stable xorshift seed retained in panic reproduction context.
        const SEED: u32 = 0x17EA_5A02;
        let mut rng = SEED;
        let count = var("DASHBOARD_FORMAT_CASES").map_or(Ok(128), |value| {
            value.parse::<usize>().checked().map(|limit| limit.clamp(1, 2048))
        })?;
        for kind in [SourceKind::Png, SourceKind::Gif] {
            let original = source(kind)?;
            for geometry in Geometry::ALL {
                let options = Options {
                    kind,
                    geometry,
                    fit: Fit::Stretch,
                    trim_end_ms: 100,
                    ..Options::default()
                };
                let converted = convert(&original, &options).checked()?;
                let asset = Asset::parse(&converted.asset).checked()?;
                let mut row = vec![0; usize::from(geometry.width()).checked_mul(2).checked()?];
                check!(
                    asset.frame(0).checked()?.rows().next(&mut row).checked()?,
                    "required first red row"
                );
                check!(row.as_chunks::<2>().0.iter().all(|pixel| *pixel == [0xF8, 0]));
                for case in 0..count {
                    let _case = generated::Case::new("format", u64::from(SEED), case);
                    rng ^= rng << 13_u32;
                    rng ^= rng >> 17_u32;
                    rng ^= rng << 5_u32;
                    let exercise = || -> Result<(), String> {
                        let mut bytes = original.clone();
                        let at = usize::try_from(rng).checked()?.checked_rem(bytes.len()).checked()?;
                        *bytes.get_mut(at).checked()? ^= 1 << (rng & 7);
                        if let Ok(result) = convert(&bytes, &options) {
                            check_eq!(
                                result.asset,
                                convert(&bytes, &options).checked()?.asset,
                                "seed={SEED:x} case={case}"
                            );
                            check_eq!(Asset::parse(&result.asset).checked()?.geometry(), geometry);
                            check_asset(&result.asset)?;
                        }
                        let mut corrupt = converted.asset.clone();
                        let offset = usize::try_from(rng).checked()?.checked_rem(corrupt.len()).checked()?;
                        *corrupt.get_mut(offset).checked()? ^= 1 << (rng & 7);
                        if case.is_multiple_of(2) {
                            // Keep table offsets fixed; independently refresh frame/global CRC
                            // to exercise pixel packet limits past integrity admission.
                            let crc = crc32(corrupt.get(52..).checked()?);
                            corrupt.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
                            let global_crc = asset_crc32(&corrupt).checked()?;
                            corrupt
                                .get_mut(28..32)
                                .checked()?
                                .copy_from_slice(&global_crc.to_le_bytes());
                        }
                        check_asset(&corrupt)
                    };
                    exercise().map_err(|error| {
                        format!(
                            "generated case: format seed={SEED:#x} index={case} geometry={geometry:?} \
                             source={kind:?}: {error}"
                        )
                    })?;
                }
            }
        }
        Ok(())
    }
}
