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
//! Pixel-exact conversion, timing, disposal and malformed-input regression cases.
extern crate alloc;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/fixtures.rs"]
mod fixtures;
#[path = "../../dashboard-config/tests/support/mod.rs"]
/// Shared checks.
pub mod support;
#[cfg(test)]
mod tests {
    //! Keep setup errors and assertion failures tied to their call sites.
    use alloc::borrow::Cow;

    use dashboard_config::Geometry;
    use dashboard_config::startup_asset::{Asset, VERSION, crc32};
    use dashboard_startup_tools::*;

    use super::support::{Checked as _, check, check_eq};
    /// Return a valid eight-bit RGBA PNG of `width` × `height` from exact row-major `pixels`.
    /// Pixels must supply four bytes per pixel.
    ///
    /// The one-pixel red source for [`png_alpha_matte_and_determinism`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs)
    /// uses a straight alpha of 128.
    ///
    /// # Errors
    /// Reports PNG header or pixel encoding failures.
    fn png_image(
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().checked()?;
            writer.write_image_data(pixels).checked()?;
        }
        Ok(bytes)
    }
    /// Return a two-pixel GIF alternating opaque red/green images, each lasting 100 ms.
    ///
    /// The two 100 ms frames in [`gif_resampling_and_loop_seeks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs)
    /// change color at 100 ms.
    ///
    /// # Errors
    /// Reports palette or animation encoding failures.
    fn gif_image() -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 2, 1, &[255, 0, 0, 0, 255, 0]).checked()?;
            for color in [0, 1] {
                let frame = gif::Frame {
                    width: 2,
                    height: 1,
                    delay: 10,
                    buffer: Cow::Owned(vec![color; 2]),
                    ..gif::Frame::default()
                };
                encoder.write_frame(&frame).checked()?;
            }
        }
        Ok(bytes)
    }
    #[test]
    /// Half-alpha red over blue produces exact rounded RGB565 bytes and deterministic output.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn png_alpha_matte_and_determinism() -> Result<(), String> {
        let source = png_image(1, 1, &[255, 0, 0, 128])?;
        let options = Options {
            fit: Fit::Stretch,
            matte_rgb: [0, 0, 255],
            ..Options::default()
        };
        let converted = convert(&source, &options).checked()?;
        check_eq!(converted.asset, convert(&source, &options).checked()?.asset);
        let asset = Asset::parse(&converted.asset).checked()?;
        check_eq!(asset.frame_count(), 1);
        let mut row = [0; 640];
        check!(
            asset.frame(0).checked()?.rows().next(&mut row).checked()?,
            "first PNG row"
        );
        check_eq!(row.get(..2).checked()?, &[0x80, 0x0F]);
        Ok(())
    }
    #[test]
    /// Converter output advertises the shared current native-asset version.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn conversion_emits_current_native_asset_format() -> Result<(), String> {
        let converted = convert(&png_image(1, 1, &[255, 0, 0, 255])?, &Options::default()).checked()?;
        check_eq!(
            u16::from_le_bytes(converted.asset.get(8..10).checked()?.try_into().checked()?),
            VERSION
        );
        Ok(())
    }
    #[test]
    /// Source boundaries, cycle wrapping and nonlooping `u64::MAX` seeks select the correct GIF frame.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn gif_resampling_and_loop_seeks() -> Result<(), String> {
        let converted = convert(
            &gif_image()?,
            &Options {
                kind: SourceKind::Gif,
                fit: Fit::Stretch,
                ..Options::default()
            },
        )
        .checked()?;
        let asset = Asset::parse(&converted.asset).checked()?;
        check_eq!(asset.cycle_ms(), 200);
        check_eq!(asset.frame_count(), 2);
        check_eq!(
            asset.frame_at(0, true, false).payload(),
            asset.frame_at(200, true, false).payload()
        );
        check!(asset.frame_at(99, true, false).payload() != asset.frame_at(100, true, false).payload());
        check_eq!(
            asset.frame_at(199, false, false).payload(),
            asset.frame_at(u64::MAX, false, false).payload()
        );
        Ok(())
    }
    #[test]
    /// Two exact sprite cells produce two frames; an indivisible grid is rejected.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn sheet_grid_and_clip() -> Result<(), String> {
        let source = png_image(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255])?;
        let options = Options {
            kind: SourceKind::SpriteSheet,
            fit: Fit::Stretch,
            sheet: Some(Sheet {
                columns: 2,
                rows: 1,
                frame_ms: 100,
            }),
            ..Options::default()
        };
        let converted = convert(&source, &options).checked()?;
        check_eq!(converted.source_frames, 2);
        check_eq!(Asset::parse(&converted.asset).checked()?.frame_count(), 2);
        let bad = Options {
            sheet: Some(Sheet {
                columns: 3,
                rows: 1,
                frame_ms: 100,
            }),
            ..options
        };
        check_eq!(convert(&source, &bad).err(), Some(ConvertError::Options));
        Ok(())
    }
    #[test]
    /// Every source prefix/trailing byte, invalid rate, empty clamped clip and oversized input fails.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn truncation_trailing_crc_and_limits() -> Result<(), String> {
        for (source, kind) in [
            (png_image(1, 1, &[0, 0, 0, 255])?, SourceKind::Png),
            (gif_image()?, SourceKind::Gif),
        ] {
            let options = Options {
                kind,
                ..Options::default()
            };
            for length in 0..source.len() {
                check!(
                    convert(source.get(..length).checked()?, &options).is_err(),
                    "{kind:?} {length}"
                );
            }
            let mut trailing = source;
            trailing.push(0);
            check_eq!(convert(&trailing, &options).err(), Some(ConvertError::Malformed));
        }
        let source = png_image(1, 1, &[0, 0, 0, 255])?;
        check_eq!(
            convert(
                &source,
                &Options {
                    sample_fps: 21,
                    ..Options::default()
                }
            )
            .err(),
            Some(ConvertError::Options)
        );
        check_eq!(
            convert(
                &source,
                &Options {
                    trim_start_ms: 1000,
                    ..Options::default()
                }
            )
            .err(),
            Some(ConvertError::Timeline)
        );
        check_eq!(
            convert(&vec![0; MAX_SOURCE_BYTES + 1], &Options::default()).err(),
            Some(ConvertError::SourceLimit)
        );
        Ok(())
    }

    #[test]
    /// Previous/Background disposal restore exact pixels; reserved disposal and user-input flags fail.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn gif_disposal_previous_background_and_reserved_controls() -> Result<(), String> {
        let mut source = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut source, 2, 1, &[255, 0, 0, 0, 255, 0, 0, 0, 255]).checked()?;
            for (buffer, left, width, dispose) in [
                (vec![0, 0], 0, 2, gif::DisposalMethod::Keep),
                (vec![1], 0, 1, gif::DisposalMethod::Previous),
                (vec![2], 1, 1, gif::DisposalMethod::Background),
                (vec![1], 0, 1, gif::DisposalMethod::Keep),
            ] {
                encoder
                    .write_frame(&gif::Frame {
                        width,
                        height: 1,
                        left,
                        delay: 10,
                        dispose,
                        buffer: Cow::Owned(buffer),
                        ..gif::Frame::default()
                    })
                    .checked()?;
            }
        }
        let converted = convert(
            &source,
            &Options {
                kind: SourceKind::Gif,
                fit: Fit::Stretch,
                ..Options::default()
            },
        )
        .checked()?;
        let asset = Asset::parse(&converted.asset).checked()?;
        let mut row = [0; 640];
        check!(
            asset.frame_at(200, false, false).rows().next(&mut row).checked()?,
            "restored previous GIF row"
        );
        check_eq!(row.get(..2).checked()?, &[0xF8, 0]);
        check_eq!(row.get(638..).checked()?, &[0, 0x1F]);
        check!(
            asset.frame_at(300, false, false).rows().next(&mut row).checked()?,
            "restored GIF background"
        );
        check_eq!(row.get(..2).checked()?, &[0x07, 0xE0]);
        check_eq!(row.get(638..).checked()?, &[0xF8, 0]);
        let gce = source.windows(3).position(|block| block == [0x21, 0xF9, 4]).checked()?;
        for flags in [0x10, 0x02] {
            let mut malformed = source.clone();
            *malformed.get_mut(gce.checked_add(3).checked()?).checked()? = flags;
            check_eq!(
                convert(
                    &malformed,
                    &Options {
                        kind: SourceKind::Gif,
                        ..Options::default()
                    }
                )
                .err(),
                Some(ConvertError::Unsupported)
            );
        }
        Ok(())
    }

    #[test]
    /// Four noisy full-frame sprites exceed the asset budget in either geometry and return no asset.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn incompressible_output_does_not_expand_asset_budget() -> Result<(), String> {
        let mut pixels = vec![0; 640 * 480 * 4];
        let mut seed = 1_234_567_u32;
        for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
            for channel in pixel.get_mut(..3).checked()? {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *channel = seed.to_be_bytes()[0];
            }
            pixel[3] = 255;
        }
        let source = png_image(640, 480, &pixels)?;
        for geometry in Geometry::ALL {
            let result = convert(
                &source,
                &Options {
                    geometry,
                    kind: SourceKind::SpriteSheet,
                    fit: Fit::Stretch,
                    sheet: Some(Sheet {
                        columns: 2,
                        rows: 2,
                        frame_ms: 100,
                    }),
                    ..Options::default()
                },
            );
            check_eq!(result.err(), Some(ConvertError::AssetLimit));
        }
        Ok(())
    }

    /// Return all native RGB565 pixels in `asset`'s nonlooping frame at elapsed `at` milliseconds.
    /// Row stride follows the stored geometry.
    ///
    /// The portrait checkerboard in [`raw_fallback_preserves_native_portrait_stride`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs)
    /// decodes all 76,800 pixels without transposition.
    ///
    /// # Errors
    /// Reports stride overflow, row decoder failure or unexpected pixel count.
    fn decoded_pixels(
        asset: &Asset<'_>,
        at: u64,
    ) -> Result<Vec<u16>, String> {
        let mut rows = asset.frame_at(at, false, false).rows();
        let mut row = vec![0; usize::from(asset.geometry().width()).checked_mul(2).checked()?];
        let mut pixels = Vec::new();
        while rows.next(&mut row).checked()? {
            pixels.extend(row.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)));
        }
        check_eq!(pixels.len(), Geometry::PIXELS);
        Ok(pixels)
    }

    #[test]
    /// Exhaustively compare every output pixel for center contain/crop/stretch in both geometries.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn fit_modes_center_letterboxing_crop_and_preserve_every_pixel() -> Result<(), String> {
        // Four square source stripes make all three fit policies distinguishable.
        let source = png_image(
            4,
            1,
            &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255],
        )?;
        for (geometry, width, height, band) in [
            (Geometry::Landscape, 320_usize, 240_usize, 80..160),
            (Geometry::Portrait, 240, 320, 130..190),
        ] {
            for fit in [Fit::Contain, Fit::Cover, Fit::Stretch] {
                let converted = convert(
                    &source,
                    &Options {
                        geometry,
                        fit,
                        matte_rgb: [255, 0, 255],
                        ..Options::default()
                    },
                )
                .checked()?;
                let asset = Asset::parse(&converted.asset).checked()?;
                check_eq!(asset.geometry(), geometry);
                let pixels = decoded_pixels(&asset, 0)?;
                for y in 0..height {
                    for x in 0..width {
                        let expected = match fit {
                            Fit::Contain if !band.contains(&y) => 0xF81F,
                            Fit::Cover => {
                                if x < width.midpoint(0) {
                                    0x07E0
                                } else {
                                    0x001F
                                }
                            }
                            Fit::Contain | Fit::Stretch => {
                                *[0xF800_u16, 0x07E0, 0x001F, 0xFFFF]
                                    .get(x.checked_div(width.checked_div(4).checked()?).checked()?)
                                    .checked()?
                            }
                        };
                        check_eq!(
                            *pixels
                                .get(y.checked_mul(width).checked()?.checked_add(x).checked()?)
                                .checked()?,
                            expected,
                            "{geometry:?} {fit:?} ({x},{y})"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    /// GIF and row-major sprites retain exact colors and 100 ms boundaries in both native strides.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn gif_and_sheet_keep_timing_and_exact_rows_in_both_geometries() -> Result<(), String> {
        let sheet = png_image(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255])?;
        for geometry in Geometry::ALL {
            for (source, kind) in [
                (gif_image()?, SourceKind::Gif),
                (sheet.clone(), SourceKind::SpriteSheet),
            ] {
                let converted = convert(
                    &source,
                    &Options {
                        geometry,
                        kind,
                        fit: Fit::Stretch,
                        sheet: (kind == SourceKind::SpriteSheet).then_some(Sheet {
                            columns: 2,
                            rows: 1,
                            frame_ms: 100,
                        }),
                        ..Options::default()
                    },
                )
                .checked()?;
                let asset = Asset::parse(&converted.asset).checked()?;
                check_eq!(asset.geometry(), geometry);
                check_eq!((asset.frame_count(), asset.cycle_ms()), (2, 200));
                for (at, color) in [(0, 0xF800), (99, 0xF800), (100, 0x07E0), (u64::MAX, 0x07E0)] {
                    check!(decoded_pixels(&asset, at)?.iter().all(|pixel| *pixel == color));
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Incompressible portrait checkerboard uses raw encoding without row/column transposition.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn raw_fallback_preserves_native_portrait_stride() -> Result<(), String> {
        let mut pixels = Vec::with_capacity(240 * 320 * 4);
        let mut expected = Vec::with_capacity(240 * 320);
        for y in 0_u16..320 {
            for x in 0_u16..240 {
                let rgb = if (x ^ y) & 1 == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 255]
                };
                pixels.extend_from_slice(&rgb);
                expected.push(if rgb[0] == 255 { 0xF800 } else { 0x07E0 });
            }
        }
        let result = convert(
            &png_image(240, 320, &pixels)?,
            &Options {
                geometry: Geometry::Portrait,
                trim_end_ms: 50,
                ..Options::default()
            },
        )
        .checked()?;
        let asset = Asset::parse(&result.asset).checked()?;
        check_eq!(
            *result.asset.get(48).checked()?,
            0,
            "incompressible rows use raw RGB565"
        );
        check_eq!(decoded_pixels(&asset, 0)?, expected);
        Ok(())
    }

    #[test]
    /// Trim uses absolute row-major source time; a one-ms terminal clip pads to one 34 ms frame.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn sheet_trim_samples_row_major_cells_and_extends_short_clips_explicitly() -> Result<(), String> {
        let source = png_image(
            2,
            2,
            &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255],
        )?;
        let options = Options {
            kind: SourceKind::SpriteSheet,
            fit: Fit::Stretch,
            sheet: Some(Sheet {
                columns: 2,
                rows: 2,
                frame_ms: 100,
            }),
            trim_start_ms: 100,
            trim_end_ms: 300,
            ..Options::default()
        };
        let converted = convert(&source, &options).checked()?;
        check_eq!(
            (
                converted.source_frames,
                converted.source_duration_ms,
                converted.trim_end_ms
            ),
            (4, 400, 300)
        );
        let asset = Asset::parse(&converted.asset).checked()?;
        check_eq!((asset.frame_count(), asset.cycle_ms()), (2, 200));
        for (at, expected) in [(0, 0x07E0), (99, 0x07E0), (100, 0x001F), (u64::MAX, 0x001F)] {
            check!(decoded_pixels(&asset, at)?.iter().all(|pixel| *pixel == expected));
        }
        let short_clip = convert(
            &source,
            &Options {
                trim_start_ms: 399,
                trim_end_ms: 10000,
                ..options
            },
        )
        .checked()?;
        check_eq!(short_clip.trim_end_ms, 400);
        let final_asset = Asset::parse(&short_clip.asset).checked()?;
        check_eq!((final_asset.frame_count(), final_asset.cycle_ms()), (1, 34));
        check!(decoded_pixels(&final_asset, 0)?.iter().all(|pixel| *pixel == 0xFFFF));
        Ok(())
    }

    #[test]
    /// Options admit inclusive rate/timeline endpoints; source-specific grid validation still runs later.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn options_boundaries_and_source_specific_grid_admission() -> Result<(), String> {
        for rate in [1, 20] {
            check!(
                Options {
                    sample_fps: rate,
                    ..Options::default()
                }
                .validate()
                .is_ok()
            );
        }
        for rate in [0, 21, u8::MAX] {
            check_eq!(
                Options {
                    sample_fps: rate,
                    ..Options::default()
                }
                .validate(),
                Err(ConvertError::Options)
            );
        }
        let valid = Options {
            trim_start_ms: 50_000,
            trim_end_ms: 60_000,
            ..Options::default()
        };
        check!(valid.validate().is_ok());
        for (start, end) in [(0, 0), (2, 1), (0, 10_001), (50_001, 60_001), (0, u32::MAX)] {
            check_eq!(
                Options {
                    trim_start_ms: start,
                    trim_end_ms: end,
                    ..valid
                }
                .validate(),
                Err(ConvertError::Options)
            );
        }
        let source = png_image(1, 1, &[255, 0, 0, 255])?;
        let options = Options {
            sheet: Some(Sheet {
                columns: 1,
                rows: 1,
                frame_ms: 100,
            }),
            ..Options::default()
        };
        check!(options.validate().is_ok());
        check_eq!(convert(&source, &options).err(), Some(ConvertError::Options));
        check!(
            convert(
                &source,
                &Options {
                    kind: SourceKind::SpriteSheet,
                    ..options
                }
            )
            .is_ok()
        );
        check_eq!(
            convert(
                &source,
                &Options {
                    kind: SourceKind::SpriteSheet,
                    ..Options::default()
                }
            )
            .err(),
            Some(ConvertError::Options)
        );
        Ok(())
    }

    #[test]
    /// Explicit zero delays and absent graphic controls both last 100 ms, but only zero delays count.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn gif_zero_delay_and_missing_control_are_distinct_metadata() -> Result<(), String> {
        let options = Options {
            kind: SourceKind::Gif,
            fit: Fit::Stretch,
            ..Options::default()
        };
        let original = gif_image()?;
        let control = original
            .windows(3)
            .position(|block| block == [0x21, 0xF9, 4])
            .checked()?;
        let expected = convert(&original, &options).checked()?;
        let mut zero_input = original.clone();
        zero_input
            .get_mut(control.checked_add(4).checked()?..control.checked_add(6).checked()?)
            .checked()?
            .fill(0);
        let zero = convert(&zero_input, &options).checked()?;
        check_eq!(zero.asset, expected.asset);
        check_eq!((zero.source_duration_ms, zero.zero_delay_frames), (200, 1));
        let mut absent_input = original;
        let control_end = control.checked_add(8).checked()?;
        check!(control_end <= absent_input.len(), "complete control block");
        let removed = absent_input.drain(control..control_end).count();
        check_eq!(removed, 8, "remove exactly one graphic control block");
        let absent = convert(&absent_input, &options).checked()?;
        check_eq!(absent.asset, expected.asset);
        check_eq!((absent.source_duration_ms, absent.zero_delay_frames), (200, 0));
        Ok(())
    }

    #[test]
    /// Check dimension, truncation and palette errors before the image decoder can run.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn malformed_gif_extents_stop_before_decoding() -> Result<(), String> {
        let options = Options {
            kind: SourceKind::Gif,
            ..Options::default()
        };
        for (width, height, expected) in [
            (0_u16, 1_u16, ConvertError::Dimensions),
            (4097, 1, ConvertError::Dimensions),
            (4096, 257, ConvertError::Dimensions),
            (4096, 256, ConvertError::Malformed),
        ] {
            let mut source = b"GIF89a".to_vec();
            source.extend_from_slice(&width.to_le_bytes());
            source.extend_from_slice(&height.to_le_bytes());
            // A 256-entry global table is one byte short, with no compressed data.
            source.extend_from_slice(&[0x87, 0, 0]);
            source.extend_from_slice(&[0; 767]);
            check_eq!(
                convert(&source, &options).err(),
                Some(expected),
                "canvas {width} x {height}"
            );
        }
        Ok(())
    }

    #[test]
    /// Keep diagnostic output independent of artwork length and pixel values.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn debug_summary_omits_artwork_bytes() -> Result<(), String> {
        let options = Options {
            kind: SourceKind::Gif,
            ..Options::default()
        };
        let converted = convert(&gif_image()?, &options).checked()?;
        let summary = format!("{converted:?}");
        check!(summary.len() < 256, "diagnostics must remain bounded");
        check!(
            summary.contains(&format!("asset_bytes: {}", converted.asset.len())),
            "report the serialized length"
        );
        check!(!summary.contains("asset: ["), "omit the image payload");
        Ok(())
    }

    #[test]
    /// Verify that a default worker recipe selects a landscape still with black letterboxes.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn default_options_and_error_messages() -> Result<(), String> {
        let options = Options::default();
        check_eq!(options.geometry, Geometry::Landscape, "default orientation");
        check_eq!(options.kind, SourceKind::Png, "default source format");
        check_eq!(options.fit, Fit::Contain, "preserve aspect ratio");
        check_eq!(options.matte_rgb, [0; 3], "letterboxes start black");
        check_eq!(options.sample_fps, 20, "default sample rate");
        check_eq!((options.trim_start_ms, options.trim_end_ms), (0, 10_000), "source clip");
        let error = convert(b"truncated", &options).err();
        check_eq!(
            error.map(|cause| cause.to_string()),
            Some("Malformed, truncated or trailing image data".to_owned()),
            "malformed sources retain a diagnosis without original bytes"
        );
        Ok(())
    }

    #[test]
    /// An application loop and comment sub-blocks do not change playback timing.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn gif_comments_and_loop_extensions_preserve_frames() -> Result<(), String> {
        let options = Options {
            kind: SourceKind::Gif,
            ..Options::default()
        };
        let header = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff";
        let image = b",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
        for application in [b"NETSCAPE2.0", b"ANIMEXTS1.0"] {
            let mut bytes = header.to_vec();
            bytes.extend_from_slice(b"!\xff\x0b");
            bytes.extend_from_slice(application);
            bytes.extend_from_slice(b"\x03\x01\xff\xff\0!\xfe\x03one\x03two\0");
            bytes.extend_from_slice(image);
            check_eq!(
                convert(&bytes, &options).map(|result| (result.source_frames, result.source_duration_ms)),
                Ok((1, 100)),
                "loop and comments must not extend the timeline"
            );
        }
        let mut truncated = header.to_vec();
        truncated.extend_from_slice(b"!\xfe\xffshort");
        check_eq!(
            convert(&truncated, &options).err(),
            Some(ConvertError::Malformed),
            "truncated comment"
        );
        Ok(())
    }

    #[test]
    /// Check full-file length and CRC against six pre-migration assets from revision `060b4f9a`.
    ///
    /// # Errors
    /// Returns the first failed fixture operation or comparison with its location.
    fn odd_crops_and_partial_alpha_retain_wire_bytes() -> Result<(), String> {
        let source = png_image(
            3,
            2,
            &[
                255, 0, 0, 1, 0, 255, 0, 127, 0, 0, 255, 254, 0, 0, 0, 0, 40, 80, 120, 128, 255, 255, 255, 255,
            ],
        )?;
        let mut actual = Vec::new();
        for geometry in Geometry::ALL {
            for fit in [Fit::Contain, Fit::Cover, Fit::Stretch] {
                let options = Options {
                    geometry,
                    fit,
                    matte_rgb: [150, 99, 47],
                    trim_end_ms: 73,
                    ..Options::default()
                };
                let converted = convert(&source, &options).checked()?;
                actual.push((converted.asset.len(), crc32(&converted.asset)));
            }
        }
        check_eq!(
            actual,
            [
                (2716, 0xA6D0_BB69),
                (2932, 0x3ACF_ACAC),
                (2932, 0xF93B_A6D3),
                (2612, 0x25CA_5341),
                (3892, 0x0408_D4E9),
                (3892, 0x0263_81FE)
            ],
            "EASA v2 legacy wire fingerprints"
        );
        Ok(())
    }

    /// Return success when clipping cannot hide the 300-cell or sixty-second source limit.
    ///
    /// # Errors
    ///
    /// Reports fixture or admission differences at exact count and duration boundaries.
    #[test]
    fn sprite_admission_bounds_precede_trimming() -> Result<(), String> {
        for (columns, frame_ms, expected) in [
            (300_u16, 200_u16, Ok((300, 60_000, 50))),
            (300, 201, Err(ConvertError::Timeline)),
            (301, 1, Err(ConvertError::Frames)),
        ] {
            let rgba = [0, 255, 0, 255].repeat(usize::from(columns));
            let source = png_image(u32::from(columns), 1, &rgba)?;
            let options = Options {
                kind: SourceKind::SpriteSheet,
                sheet: Some(Sheet {
                    columns,
                    rows: 1,
                    frame_ms,
                }),
                trim_end_ms: 50,
                ..Options::default()
            };
            check_eq!(
                convert(&source, &options)
                    .map(|result| (result.source_frames, result.source_duration_ms, result.trim_end_ms)),
                expected,
                "{columns} columns at {frame_ms} ms"
            );
        }
        Ok(())
    }

    /// Return success if a 33 ms tail coalesces and exactly 34 ms remains visible.
    ///
    /// # Errors
    ///
    /// Reports a changed deadline or a wrong red-to-green transition.
    #[test]
    fn terminal_sample_at_minimum_frame_duration() -> Result<(), String> {
        let source = png_image(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255])?;
        for (trim_end_ms, count, last) in [(83_u32, 1_usize, 0xF800_u16), (84, 2, 0x07E0)] {
            let options = Options {
                kind: SourceKind::SpriteSheet,
                sheet: Some(Sheet {
                    columns: 2,
                    rows: 1,
                    frame_ms: 50,
                }),
                fit: Fit::Stretch,
                trim_end_ms,
                ..Options::default()
            };
            let converted = convert(&source, &options).checked()?;
            let asset = Asset::parse(&converted.asset).checked()?;
            check_eq!((asset.frame_count(), asset.cycle_ms()), (count, trim_end_ms));
            check!(decoded_pixels(&asset, 49)?.iter().all(|pixel| *pixel == 0xF800));
            check!(decoded_pixels(&asset, 50)?.iter().all(|pixel| *pixel == last));
        }
        Ok(())
    }

    /// Return success if a 4096-to-1 cover crop maps the central pair across the screen.
    ///
    /// # Errors
    ///
    /// Reports a shifted center, overflow or unexpected matte pixel at either native stride.
    #[test]
    fn narrow_source_cover_maps_central_pixels() -> Result<(), String> {
        let mut source = vec![[0, 0, 0, 255]; 4096];
        *source.get_mut(2047).checked()? = [255, 0, 0, 255];
        *source.get_mut(2048).checked()? = [0, 255, 0, 255];
        for (width, height, geometry) in [(4096, 1, Geometry::Portrait), (1, 4096, Geometry::Landscape)] {
            let image = png_image(width, height, source.as_flattened())?;
            let options = Options {
                geometry,
                fit: Fit::Cover,
                ..Options::default()
            };
            let converted = convert(&image, &options).checked()?;
            let asset = Asset::parse(&converted.asset).checked()?;
            let pixels = decoded_pixels(&asset, 0)?;
            for (row, line) in pixels.chunks_exact(usize::from(geometry.width())).enumerate() {
                for (column, &pixel) in line.iter().enumerate() {
                    let axis = if geometry == Geometry::Portrait { column } else { row };
                    check_eq!(
                        pixel,
                        if axis < 120 { 0xF800 } else { 0x07E0 },
                        "{geometry:?} at {column},{row}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Return success if an incomplete RGB triple is rejected even when the only pixel uses an intact entry.
    ///
    /// # Errors
    ///
    /// Reports fixture, valid red pixel or malformed palette rejection mismatches.
    #[test]
    fn png_incomplete_palette_returns_decode_error() -> Result<(), String> {
        let mut source = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut source, 1, 1);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(&[255, 0, 0]);
            let mut writer = encoder.write_header().checked()?;
            writer.write_image_data(&[0]).checked()?;
            writer.finish().checked()?;
        }
        let options = Options {
            fit: Fit::Stretch,
            ..Options::default()
        };
        let valid = convert(&source, &options).checked()?;
        let asset = Asset::parse(&valid.asset).checked()?;
        check!(decoded_pixels(&asset, 0)?.iter().all(|pixel| *pixel == 0xF800));

        // Keep the signature, IHDR, compressed pixels and trailer. A correct CRC ensures the
        // incomplete second entry reaches the decoder after container preflight.
        let (header, chunks) = source.split_first_chunk::<33>().checked()?;
        let (palette, suffix) = chunks.split_first_chunk::<15>().checked()?;
        check_eq!(palette.get(..11).checked()?, b"\0\0\0\x03PLTE\xFF\0\0");
        let body = b"PLTE\xFF\0\0\x80";
        let mut broken = header.to_vec();
        broken.extend_from_slice(&4_u32.to_be_bytes());
        broken.extend_from_slice(body);
        broken.extend_from_slice(&crc32(body).to_be_bytes());
        broken.extend_from_slice(suffix);
        check_eq!(convert(&broken, &options).err(), Some(ConvertError::Decode));
        Ok(())
    }

    /// Return success when monochrome, alpha, RGB, 16-bit and indexed PNGs match the native pixels.
    ///
    /// # Errors
    ///
    /// Reports encoder, conversion or color mismatches including palette transparency.
    #[test]
    fn png_channels_expand_before_blending() -> Result<(), String> {
        use png::{BitDepth, ColorType};
        for (color, depth, bytes, expected) in [
            (ColorType::Grayscale, BitDepth::One, &[0x80_u8][..], 0xFFFF_u16),
            (ColorType::GrayscaleAlpha, BitDepth::Eight, &[255, 128][..], 0x8410),
            (ColorType::Rgb, BitDepth::Eight, &[0, 255, 0][..], 0x07E0),
            (
                ColorType::Rgba,
                BitDepth::Sixteen,
                &[255, 0, 0, 255, 0, 255, 255, 0][..],
                0xF800,
            ),
            (ColorType::Indexed, BitDepth::One, &[0x80][..], 0x0010),
        ] {
            let mut source = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut source, 1, 1);
                encoder.set_color(color);
                encoder.set_depth(depth);
                if color == ColorType::Indexed {
                    encoder.set_palette(&[255, 0, 0, 0, 0, 255]);
                    encoder.set_trns(&[255, 128]);
                }
                let mut writer = encoder.write_header().checked()?;
                writer.write_image_data(bytes).checked()?;
                writer.finish().checked()?;
            }
            let options = Options {
                fit: Fit::Stretch,
                ..Options::default()
            };
            let converted = convert(&source, &options).checked()?;
            let asset = Asset::parse(&converted.asset).checked()?;
            check!(
                decoded_pixels(&asset, 0)?.iter().all(|pixel| *pixel == expected),
                "{color:?} {depth:?}"
            );
        }
        Ok(())
    }
}
