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
//! Gauge pixel geometry, visible cache identity, raw peak/reference decorations and bounded widget ownership.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
#[path = "redraw/paint.rs"]
pub mod paint;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Gauge pixel geometry, visible cache identity, raw peak/reference decorations and bounded widget ownership.
    use std::{env, fs, path};

    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::configured_scene::Layout;
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::{AlignedFrame, colors};
    use embedded_graphics::pixelcolor::raw::RawU16;

    use super::checks::{Checked as _, check, check_eq};
    use super::paint::PaintLog;
    use super::redraw;

    /// Invalid, non-ASCII and oversized primary values must render the same complete
    /// fallback glyphs as a literal FIT! in the gauge's own lane.
    ///
    /// # Errors
    /// Returns an error on truncation or a different fallback at a size boundary.
    #[test]
    fn gauge_value_fallback_uses_its_own_lane_at_scale_transitions() -> Result<(), String> {
        use dashboard_host_validation::widgets::gauge::{Reading, draw};
        use embedded_graphics::prelude::{Point, Size};
        use embedded_graphics::primitives::Rectangle;
        let mut reference = AlignedFrame::boxed();
        let mut actual = AlignedFrame::boxed();
        for size in [
            Size::new(20, 28),
            Size::new(76, 80),
            Size::new(116, 59),
            Size::new(116, 60),
            Size::new(156, 99),
            Size::new(156, 100),
            Size::new(236, 139),
        ] {
            let render = |frame: &mut AlignedFrame, text| {
                frame.0.fill(0x55);
                draw(
                    &mut St7789Renderer::new(&mut frame.0),
                    GaugeKind::Horizontal,
                    Rectangle::new(Point::new(2, 29), size),
                    Reading {
                        min: -1.,
                        max: 3.,
                        value: None,
                        peak: None,
                    },
                    text,
                    false,
                    (colors::WHITE, colors::RED, colors::GRAY, colors::YELLOW),
                );
            };
            render(&mut reference, "FIT!");
            check!(
                reference.0.as_chunks::<2>().0.contains(&[255, 255]),
                "fallback missing {size:?}"
            );
            for value in ["", "12345678901234567", "12\n3", "\u{2212}0"] {
                render(&mut actual, value);
                check!(actual.0 == reference.0, "fallback {size:?} for {value:?}");
            }
        }
        Ok(())
    }

    /// Prepared subpixel motion with identical text/decoration pixels leaves both physical buffers clean for every
    /// graphical gauge.
    ///
    /// # Errors
    /// Returns an error for a redundant repaint during subpixel motion.
    #[test]
    fn prepared_subpixel_gauge_motion_keeps_both_buffers_clean() -> Result<(), String> {
        use dashboard_host_validation::presentation::PresentationState;
        for kind in GaugeKind::ALL.into_iter().filter(|style| !style.is_numeric()) {
            let mut raw = default_config();
            raw.widgets.truncate(1);
            let w = raw.widgets.first_mut().checked()?;
            w.gauge.kind = kind;
            w.gauge.expand = false;
            w.display.decimals = 0;
            w.display.extrema = false;
            w.display.average = false;
            w.display.graph = false;
            w.display.trend = false.into();
            w.advanced.smoothing_ms = 5000;
            w.advanced.peak_mode = PeakSelection::Off;
            w.advanced.reference_mode = ReferenceMode::Zero;
            w.advanced
                .set_bands(&[
                    Band::new(-1., 0., Color(0x07E0), "LOW").checked()?,
                    Band::new(0., 1., Color(0x07FF), "MID").checked()?,
                    Band::new(1., 3., Color(0xF81F), "HIGH").checked()?,
                ])
                .checked()?;
            let config = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo_configured(&config);
            let mut presentation = PresentationState::new();
            let mut cache = DashboardCache::new();
            let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            let mut previous = None;
            for (now, value) in [(0, 1.), (100, 1.001)] {
                check!(model.ingest_batch([value; 8], now));
                let snapshot = model.snapshot();
                let readings = presentation.prepare(&config, &snapshot, 1, now, false);
                let mut scene = scene(&config, &snapshot, now);
                scene.readings = Some(&readings);
                let mut full = AlignedFrame::boxed();
                scene.draw_full(&mut St7789Renderer::new(&mut full.0));
                if let Some(prior) = previous.as_ref() {
                    check_eq!(&full.0[..], prior);
                }
                for (slot, frame) in frames.iter_mut().enumerate() {
                    let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene);
                    check!(frame.0 == full.0);
                    if now > 0 {
                        check_eq!(redraw.cells, 0, "redundant draw {kind:?}/{slot}");
                    }
                }
                previous = Some(full.0.to_vec());
            }
        }
        Ok(())
    }

    // These pixels catch missing production marker integration, smoothed peaks,
    // unsupported numeric decoration and writes beyond the owning cell.
    /// All gauge/span variants retain raw peaks/static bands, omit unsupported numeric decoration and stay inside their
    /// cell.
    ///
    /// Compares lossless reviewed RLE pixels; `GAUGE_EVIDENCE_DIR` optionally writes crops and `BLESS_GAUGE_GOLDENS`
    /// explicitly replaces the fixture.
    ///
    /// # Errors
    /// Returns an error for a misplaced band or raw peak marker.
    #[test]
    fn advanced_gauge_markers_use_prepared_raw_peaks_and_static_bands_in_every_span() -> Result<(), String> {
        use dashboard_host_validation::presentation::PresentationState;
        let mut golden = Vec::new();
        for kind in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                let (config, rect) = marker_fixture(kind, span)?;
                let mut model = AcquisitionModel::demo_configured(&config);
                let mut presentation = PresentationState::new();
                check!(model.ingest_batch([0.; 8], 0));
                check!(
                    presentation
                        .prepare(&config, &model.snapshot(), 1, 0, false)
                        .widget(0)
                        .is_some()
                );
                check!(model.ingest_batch([2.; 8], 100));
                let snapshot = model.snapshot();
                let mut cache = DashboardCache::new();
                let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
                for now in [100, 4000] {
                    let prepared = presentation.prepare(&config, &snapshot, 1, now, false);
                    let mut scene = scene(&config, &snapshot, now);
                    scene.readings = Some(&prepared);
                    if now == 100 {
                        check!(prepared.widget(0).checked()?.value.checked()? < 0.1);
                    }
                    let mut full = AlignedFrame::boxed();
                    scene.draw_full(&mut St7789Renderer::new(&mut full.0));
                    for (i, frame) in frames.iter_mut().enumerate() {
                        let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                        redraw::check(redraw, &scene);
                        check!(frame.0 == full.0, "{kind:?}/{span:?}/{now}");
                    }
                    let mut cell = AlignedFrame::boxed();
                    cell.0.fill(0x5A);
                    scene.draw_cell(&mut St7789Renderer::new(&mut cell.0), 0);
                    for y in 0..240 {
                        for x in 0..320 {
                            if x < usize::from(rect.x)
                                || x >= usize::from(rect.x + rect.width)
                                || y < usize::from(rect.y)
                                || y >= usize::from(rect.y + rect.height)
                            {
                                check_eq!(cell.pixel(x, y), 0x5A5A);
                            }
                        }
                    }
                    for color in [0x07E0_u16, 0x07FF, 0xF81F] {
                        let seen = cell
                            .0
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .any(|pixel| *pixel == color.to_be_bytes());
                        check_eq!(seen, !kind.is_numeric(), "band {color:x} {kind:?}/{span:?}/{now}");
                    }
                    let peak_seen = cell
                        .0
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .any(|pixel| *pixel == 0xFFE0_u16.to_be_bytes());
                    check_eq!(
                        peak_seen,
                        !kind.is_numeric() && now == 100,
                        "raw peak {kind:?}/{span:?}/{now}"
                    );
                    record_cell(&mut golden, &cell, rect, kind, span, now)?;
                }
            }
        }
        let path = path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gauge-markers.rle");
        if env::var_os("BLESS_GAUGE_GOLDENS").is_some() {
            fs::write(&path, &golden).checked()?;
        }
        check_eq!(
            golden,
            fs::read(path).checked()?,
            "reviewed lossless RGB565 gauge matrix"
        );
        Ok(())
    }

    /// Returns lossless runs of `pixels` as little-endian nonzero u16 counts plus big-endian RGB565 words; long runs
    /// split at 65535.
    ///
    /// # Errors
    /// Returns an error for an empty segment or an unrepresentable run count.
    fn rle_pixels(pixels: &[u16]) -> Result<Vec<u8>, String> {
        let mut output = Vec::new();
        for run in pixels.chunk_by(|left, right| left == right) {
            for segment in run.chunks(usize::from(u16::MAX)) {
                output.extend_from_slice(&u16::try_from(segment.len()).checked()?.to_le_bytes());
                output.extend_from_slice(&segment.first().checked()?.to_be_bytes());
            }
        }
        Ok(output)
    }

    /// Wider compact gauges enlarge short digits while long readouts still match a complete independent glyph oracle.
    ///
    /// # Errors
    /// Returns an error for a clipped digit or a lost size increase.
    #[test]
    fn wide_compact_gauges_give_short_values_larger_complete_digits() -> Result<(), String> {
        use dashboard_host_validation::widgets::gauge::{Reading, draw};
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_4X6;
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        use embedded_graphics::text::{Baseline, Text, TextStyleBuilder};
        for kind in GaugeKind::ALL.into_iter().filter(|kind| !kind.is_numeric()) {
            let count = |width, text| {
                let mut frame = AlignedFrame::boxed();
                draw(
                    &mut St7789Renderer::new(&mut frame.0),
                    kind,
                    Rectangle::new(Point::new(2, 40), Size::new(width, 72)),
                    Reading {
                        min: -1.,
                        max: 3.,
                        value: Some(1.),
                        peak: None,
                    },
                    text,
                    false,
                    (colors::YELLOW, colors::RED, colors::GRAY, colors::WHITE),
                );
                frame
                    .0
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter(|pixel| **pixel == 0xFFE0_u16.to_be_bytes())
                    .count()
            };
            check!(
                count(156, "0.04") > count(76, "0.04").checked_mul(3).checked()?.checked_div(2).checked()?,
                "wide digits {kind:?}"
            );
            // Compare every value-colour pixel in the independent readout lane.
            // A Dial hub cannot satisfy this complete-string oracle.
            let text = "-1000000.000C";
            let mut actual = AlignedFrame::boxed();
            draw(
                &mut St7789Renderer::new(&mut actual.0),
                kind,
                Rectangle::new(Point::new(2, 40), Size::new(156, 72)),
                Reading {
                    min: -1.,
                    max: 3.,
                    value: Some(1.),
                    peak: None,
                },
                text,
                false,
                (colors::YELLOW, colors::RED, colors::GRAY, colors::WHITE),
            );
            let mut expected = AlignedFrame::boxed();
            // 13 four-pixel glyphs + two outline pixels =54, centered in78.
            check_eq!(
                Text::with_text_style(
                    text,
                    Point::new(93, 54),
                    MonoTextStyle::new(&FONT_4X6, colors::YELLOW),
                    TextStyleBuilder::new().baseline(Baseline::Top).build(),
                )
                .draw(&mut St7789Renderer::new(&mut expected.0))
                .map(|cursor| cursor.y),
                Ok(54_i32)
            );
            let mut glyphs = 0;
            for y in 53..89 {
                for x in 80..158 {
                    let wanted = expected.pixel(x, y) == 0xFFE0;
                    glyphs += usize::from(wanted);
                    check_eq!(actual.pixel(x, y) == 0xFFE0, wanted, "full readout {kind:?}/{x}/{y}");
                }
            }
            check!(glyphs > 0);
        }
        Ok(())
    }

    /// Reference/peak/band graphics are affine-unit invariant; out-of-range markers disappear instead of clamping into
    /// view.
    ///
    /// # Errors
    /// Returns an error for a displaced reference, band boundary or peak outside its scale.
    #[test]
    fn reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values() -> Result<(), String> {
        use dashboard_host_validation::presentation::Unit;
        use dashboard_host_validation::widgets::gauge::{Decorations, Paint, Reading, draw_decorated};
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        for kind in GaugeKind::ALL.into_iter().filter(|style| !style.is_numeric()) {
            let mut reference_pixels = None;
            for (unit, min, max, peak) in [
                (Unit::Celsius, -1., 1., 0.5),
                (Unit::Fahrenheit, 30.2, 33.8, 32.9),
                (Unit::Bar, -1., 1., 0.5),
                (Unit::Kpa, -100., 100., 50.),
                (Unit::Psi, -14.503_774, 14.503_774, 7.251_887),
                (Unit::Volts, -1., 1., 0.5),
                (Unit::Lambda, -1., 1., 0.5),
                (Unit::Afr, -14.7, 14.7, 7.35),
            ] {
                let mut advanced = AdvancedDisplay::for_channel(Channel::Boost, false);
                advanced.reference_mode = ReferenceMode::Zero;
                advanced
                    .set_bands(&[
                        Band::new(-2., 0., Color(0x07E0), "LEFT").checked()?,
                        Band::new(0., 0.5, Color(0x07FF), "MID").checked()?,
                        Band::new(0.5, 2., Color(0xF81F), "RIGHT").checked()?,
                    ])
                    .checked()?;
                let draw = |settings: &AdvancedDisplay, observed_peak| {
                    let mut frame = AlignedFrame::boxed();
                    draw_decorated(
                        &mut St7789Renderer::new(&mut frame.0),
                        kind,
                        Rectangle::new(Point::new(10, 30), Size::new(100, 80)),
                        Reading {
                            min,
                            max,
                            value: None,
                            peak: observed_peak,
                        },
                        "--",
                        false,
                        Paint {
                            colors: (colors::WHITE, colors::RED, colors::GRAY, colors::WHITE),
                            decorations: Some(Decorations {
                                settings,
                                unit,
                                stoich: 14.7,
                                peak_color: colors::YELLOW,
                            }),
                        },
                    );
                    frame
                };
                let frame = draw(&advanced, Some(peak));
                // Compare only the graphic lane: numeric endpoint units differ.
                let graphic = frame.0.get(30 * 640..78 * 640).checked()?.to_vec();
                if let Some(expected) = reference_pixels.as_ref() {
                    check_eq!(&graphic, expected, "{kind:?}/{unit:?}");
                }
                reference_pixels = Some(graphic);
                advanced.reference_mode = ReferenceMode::Off;
                let absent = draw(&advanced, None);
                for value in [-2., 2.] {
                    advanced.reference_mode = ReferenceMode::Manual;
                    advanced.reference = value;
                    let clipped = draw(&advanced, Some(unit.value(value, 14.7)));
                    check!(absent.0 == clipped.0, "out-of-range glyph {kind:?}/{unit:?}/{value}");
                }
            }
        }
        Ok(())
    }

    /// Held-peak expiry and statistics reset alter both buffer rasters; view-local lookup resolves the correct global
    /// widget rule.
    ///
    /// # Errors
    /// Returns an error for a lingering peak or incorrect global rule lookup.
    #[test]
    fn peak_only_expiry_and_reset_repair_both_buffers_and_raw_lookup_uses_global_rule() -> Result<(), String> {
        use dashboard_host_validation::presentation::PresentationState;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Minimum;
        raw.views
            .push(View {
                id: 2,
                name: "PEAK".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        let mut w = raw.widgets.first().checked()?.clone();
        w.id = 100;
        w.view = 2;
        w.gauge.kind = GaugeKind::Horizontal;
        w.gauge.expand = true;
        w.display.average = false;
        w.display.extrema = false;
        w.advanced.peak_mode = PeakSelection::Maximum;
        w.advanced.peak_hold_ms = 200;
        w.advanced.reference_mode = ReferenceMode::Manual;
        w.advanced.reference = 9.;
        raw.widgets.push(w).checked()?;
        let cfg = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        check!(model.ingest_batch([5.; 8], 0));
        check!(model.ingest_batch([1.; 8], 100));
        let mut state = PresentationState::new();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut previous = None;
        for (now, reset, max, peak) in [
            (100, false, 5., Some(5.)),
            (200, false, 5., None),
            (201, true, 3., None),
        ] {
            model.tick(now);
            if reset {
                check!(model.reset_statistics(1));
            }
            let snapshot = model.snapshot();
            let prepared = state.prepare(&cfg, &snapshot, 2, now, false);
            let mut scene = scene(&cfg, &snapshot, now);
            scene.layout = Layout::new(&cfg, 2, false);
            // View-local slot zero refers to global rule one, whose mode is Maximum.
            check_eq!(scene.gauge_reading(0).checked()?.peak, peak);
            scene.readings = Some(&prepared);
            let reading = scene.gauge_reading(0).checked()?;
            check_eq!((reading.min, reading.max, reading.peak), (-1., max, peak));
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            if let Some(old) = previous {
                check!(full.0.to_vec() != old, "visible peak/reset transition");
            }
            previous = Some(full.0.to_vec());
            for (index, frame) in frames.iter_mut().enumerate() {
                check!(cache.draw(&mut St7789Renderer::new(&mut frame.0), index, &scene).cells & 1 != 0);
                check!(frame.0 == full.0);
            }
        }
        Ok(())
    }

    /// Each widget clears its outer background once and adds only the warning inset when active, preserving
    /// gutters/neighbors.
    ///
    /// # Errors
    /// Returns an error for a repeated background fill or damaged warning inset.
    #[test]
    fn widget_clears_each_background_once_and_preserves_warning_inset() -> Result<(), String> {
        use embedded_graphics::pixelcolor::Rgb565;
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;

        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            let config = background_fixture(span)?;
            let widget = config.config().widgets.first().checked()?;
            let rect = widget.placement.rect().checked()?;
            let outer = Rectangle::new(Point::new(0, 26), Size::new(rect.width.into(), rect.height.into()));
            let interior = Rectangle::new(Point::new(2, 28), outer.size - Size::new(4, 4));
            let mut model = AcquisitionModel::demo_configured(&config);
            for now in [0, 1] {
                check!(model.ingest_batch([150.; 8], now));
            }
            let snapshot = model.snapshot();
            for (now, blink, warning) in [
                (1, false, false),
                (2, true, true),
                (3, false, false),
                (4000, true, false),
            ] {
                let mut scene = scene(&config, &snapshot, now);
                scene.blink_on = blink;
                check_eq!(
                    scene.layout.as_ref().checked()?.alarm_active(0, &snapshot, now) && blink,
                    warning
                );
                let mut frame = AlignedFrame::boxed();
                frame.0.fill(0x5A);
                let mut target = PaintLog::new(St7789Renderer::new(&mut frame.0));
                scene.draw_cell(&mut target, 0);
                check!(target.work().1 >= outer.size.width.strict_mul(outer.size.height));
                let large: Vec<_> = target
                    .fills()
                    .iter()
                    .filter(|entry| entry.0.size.width > 60 && entry.0.size.height > 60)
                    .copied()
                    .collect();
                let color = |color: Color| Rgb565::from(RawU16::new(color.0));
                let mut expected = vec![(outer, color(widget.colors.background))];
                if warning {
                    expected.push((interior, color(widget.colors.warning.background)));
                }
                check_eq!(large, expected, "{span:?}, now={now}");
                // Independent blank-pixel oracle: warning changes only the inset,
                // the normal background gutter and adjacent widget stay intact.
                check_eq!(frame.pixel(1, 130), widget.colors.background.0);
                check_eq!(
                    frame.pixel(3, 130),
                    if warning {
                        widget.colors.warning.background.0
                    } else {
                        widget.colors.background.0
                    }
                );
                check_eq!(frame.pixel(usize::from(rect.width), 130), 0x5A5A);
            }
        }
        Ok(())
    }

    /// Background palette changes affect independently chosen blank pixels and invalidate both retained buffers.
    ///
    /// # Errors
    /// Returns an error for a wrong palette color or stale background.
    #[test]
    fn widget_background_palette_is_rendered_and_invalidated_on_both_buffers() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let model = AcquisitionModel::demo();
        let snapshot = model.snapshot();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut cache = DashboardCache::new();
        let mut raw = config.config().clone();
        raw.widgets.first_mut().checked()?.colors.background = Color::rgb(0, 16, 32);
        let custom = validate(raw).checked()?;
        for variant in [&config, &custom] {
            let scene = scene(variant, &snapshot, 0);
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            // Blank interior pixel is independent of text and of unavailable status.
            let pixel = (130 * 320 + 3) * 2;
            check_eq!(
                full.0.get(pixel..pixel + 2).checked()?,
                variant
                    .config()
                    .widgets
                    .first()
                    .checked()?
                    .colors
                    .background
                    .0
                    .to_be_bytes()
            );
            for (i, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(full.0 == frame.0);
            }
        }
        Ok(())
    }

    /// Indicator normalization matches independent 0/256/512/1024 endpoints and rejects missing/nonfinite values or
    /// invalid ranges.
    ///
    /// # Errors
    /// Returns an error for a wrong level or unexpected input admission.
    #[test]
    fn indicator_level_has_independent_endpoint_and_failure_oracles() -> Result<(), String> {
        use dashboard_host_validation::widgets::gauge::Reading;
        for (value, expected) in [
            (-100.0, 0),
            (-1.0, 0),
            (0.0, 256),
            (1.0, 512),
            (3.0, 1024),
            (1_000_000.0, 1024),
        ] {
            check_eq!(
                Reading {
                    peak: None,
                    min: -1.0,
                    max: 3.0,
                    value: Some(value)
                }
                .level(),
                Some(expected)
            );
        }
        for value in [None, Some(f32::NAN), Some(f32::INFINITY)] {
            check_eq!(
                Reading {
                    peak: None,
                    min: 0.0,
                    max: 1.0,
                    value
                }
                .level(),
                None
            );
        }
        for (min, max) in [(0.0, 0.0), (1.0, 0.0), (f32::NAN, 1.0), (0.0, f32::INFINITY)] {
            check_eq!(
                Reading {
                    peak: None,
                    min,
                    max,
                    value: Some(0.0)
                }
                .level(),
                None
            );
        }
        Ok(())
    }

    /// Every channel/span/graphical-gauge combination retains full-render parity and cell clipping for extreme, normal
    /// and stale values.
    ///
    /// # Errors
    /// Returns an error for overflowing gauge content or stale retained pixels.
    #[test]
    fn gauge_matrix_fits_every_channel_span_and_value_and_matches_retained_frames() -> Result<(), String> {
        for channel in Channel::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                for kind in GaugeKind::ALL.into_iter().filter(|kind| !kind.is_numeric()) {
                    let mut raw = default_config();
                    raw.widgets.clear();
                    let mut widget = default_widget(
                        channel,
                        1,
                        1,
                        Placement {
                            column: 2,
                            row: 0,
                            span,
                        },
                    );
                    widget.gauge.kind = kind;
                    widget.gauge.expand = true;
                    widget.display.average = true;
                    widget.display.extrema = true;
                    widget.display.trend = true.into();
                    widget.display.decimals = 3;
                    let min = widget.gauge.min;
                    let max = widget.gauge.max;
                    let rect = widget.placement.rect().checked()?;
                    raw.widgets.push(widget).checked()?;
                    let config = validate(raw).checked()?;
                    let mut model = AcquisitionModel::demo();
                    let mut cache = DashboardCache::new();
                    let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
                    for (at, value) in [-1_000_000.0, min, f32::midpoint(min, max), max, 1_000_000.0]
                        .into_iter()
                        .enumerate()
                    {
                        check!(model.ingest_batch([value; 8], u64::try_from(at).checked()?));
                        let snapshot = model.snapshot();
                        for stale in [false, true] {
                            let mut scene = scene(
                                &config,
                                &snapshot,
                                if stale {
                                    4000 + u64::try_from(at).checked()?
                                } else {
                                    u64::try_from(at).checked()?
                                },
                            );
                            scene.boost_psi = at.is_multiple_of(2);
                            let mut full = AlignedFrame::boxed();
                            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
                            for (i, frame) in frames.iter_mut().enumerate() {
                                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                                redraw::check(redraw, &scene);
                                check!(full.0 == frame.0, "{channel:?}/{span:?}/{kind:?}/{value}/{stale}");
                            }
                            let mut owned = AlignedFrame::boxed();
                            owned.0.fill(0x5A);
                            scene.draw_cell(&mut St7789Renderer::new(&mut owned.0), 0);
                            for row in 0..240_usize {
                                let start = row * 640;
                                let bytes = owned.0.get(start..start + 640).checked()?;
                                if (usize::from(rect.y)..usize::from(rect.y + rect.height)).contains(&row) {
                                    check!(
                                        bytes
                                            .get(..usize::from(rect.x) * 2)
                                            .checked()?
                                            .iter()
                                            .all(|byte| *byte == 0x5A)
                                    );
                                    check!(
                                        bytes
                                            .get(usize::from(rect.x + rect.width) * 2..)
                                            .checked()?
                                            .iter()
                                            .all(|byte| *byte == 0x5A)
                                    );
                                } else {
                                    check!(bytes.iter().all(|byte| *byte == 0x5A));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Expiring hidden statistics/trend cannot dirty compact gauge pixels in either buffer.
    ///
    /// # Errors
    /// Returns an error for a repaint caused by hidden statistics or trend.
    #[test]
    fn hidden_statistics_and_trend_do_not_dirty_a_compact_gauge() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.clear();
        let mut widget = default_widget(
            Channel::Oil,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        widget.gauge.kind = GaugeKind::Vertical;
        raw.widgets.push(widget).checked()?;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([80.0; 8], 0));
        check!(model.ingest_batch([90.0; 8], 1));
        let snapshot = model.snapshot();
        let mut cache = DashboardCache::new();
        let first = scene(&config, &snapshot, 1);
        check!(cache.prepare(0, &first).clear);
        check!(cache.prepare(1, &first).clear);
        for now in [751, 2002] {
            let later = scene(&config, &snapshot, now);
            for buffer in 0..2 {
                check_eq!(cache.prepare(buffer, &later).cells, 0);
            }
        }
        Ok(())
    }

    /// Unit changes and statistics reset repair stale/unavailable gauge ranges on both buffers without inventing a live
    /// indicator.
    ///
    /// # Errors
    /// Returns an error for stale unit or reset pixels during data loss.
    #[test]
    fn unavailable_gauge_unit_toggle_and_reset_repair_both_buffers() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.gauge.kind = GaugeKind::Circular;
        raw.widgets.first_mut().checked()?.gauge.expand = true;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([5.0; 8], 0));
        check!(model.ingest_batch([1.0; 8], 1));
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for (psi, reset) in [(false, false), (true, false), (true, true), (false, false)] {
            if reset {
                check!(model.reset_statistics(1));
            }
            let snapshot = model.snapshot();
            let mut scene = scene(&config, &snapshot, 4000);
            scene.boost_psi = psi;
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            for (i, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(full.0 == frame.0, "stale psi={psi} reset={reset}");
            }
        }
        Ok(())
    }

    /// Returns a Demo view 1 scene borrowing `config`/`snapshot` at `now` milliseconds, with FPS/overlay/blink
    /// disabled.
    fn scene<'scene>(
        config: &'scene ValidatedConfig,
        snapshot: &'scene DashboardSnapshot,
        now: u64,
    ) -> DashboardScene<'scene> {
        DashboardScene {
            readings: None,
            layout: Layout::new(config, 1, false),
            measurements: snapshot,
            status: VehicleStatus::Demo,
            now_ms: now,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        }
    }

    /// Every gauge style produces a distinct complete image, and switching styles repairs both retained buffers.
    ///
    /// # Errors
    /// Returns an error for an indistinguishable indicator or stale buffer.
    #[test]
    fn every_gauge_draws_a_distinct_indicator_and_repairs_both_buffers() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.1, 80.0, 90.0, 75.0, 30.0, 700.0, 13.8, 0.9], 0));
        let snapshot = model.snapshot();
        let mut pictures = Vec::new();
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for kind in GaugeKind::ALL {
            let mut raw = default_config();
            raw.widgets.truncate(1);
            raw.widgets.first_mut().checked()?.gauge.kind = kind;
            let config = validate(raw).checked()?;
            let scene = scene(&config, &snapshot, 0);
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            for (i, frame) in buffers.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == full.0);
            }
            check!(
                pictures.iter().all(|pixel: &Vec<u8>| *pixel != full.0.to_vec()),
                "style {kind:?} is indistinguishable"
            );
            pictures.push(full.0.to_vec());
        }
        Ok(())
    }

    /// Needle movement below numeric precision and expanded-scale changes preserve retained/full pixel equality.
    ///
    /// # Errors
    /// Returns an error for a needle that ignores sub-digit motion or scale changes.
    #[test]
    fn needle_changes_below_numeric_rounding_and_when_only_scale_changes() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.display.decimals = 0;
        raw.widgets.first_mut().checked()?.display.extrema = false;
        raw.widgets.first_mut().checked()?.gauge = Gauge {
            kind: GaugeKind::Dial,
            min: 0.0,
            max: 1.0,
            expand: true,
        };
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo();
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for (now, value) in [(0, 0.11), (1, 0.12), (2, 3.0), (3, 0.12)] {
            check!(model.ingest_batch([value, 80.0, 90.0, 75.0, 30.0, 700.0, 13.8, 0.9], now));
            let snapshot = model.snapshot();
            let scene = scene(&config, &snapshot, now);
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            for (i, frame) in buffers.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == full.0);
            }
        }
        Ok(())
    }

    /// Only source-qualified finite vehicle samples expand ranges; faults keep values unavailable and statistics reset
    /// restores configured bounds.
    ///
    /// # Errors
    /// Returns an error for unqualified range expansion or an incomplete reset.
    #[test]
    fn vehicle_gauges_expand_only_on_accepted_samples_and_reset_with_statistics() -> Result<(), String> {
        use dashboard_host_validation::samples::{DataMode, Quality, Quantity, Sample, SensorId, Source};
        use dashboard_host_validation::widgets::gauge::Reading;
        let mut raw = default_config();
        raw.widgets.clear();
        let mut w = default_widget(
            Channel::Water,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::TwoByTwo,
            },
        );
        w.gauge = Gauge {
            kind: GaugeKind::Circular,
            min: 60.,
            max: 110.,
            expand: true,
        };
        w.colors.background = Color::rgb(0, 16, 32);
        raw.widgets.push(w).checked()?;
        let config = validate(raw).checked()?;
        let admitted = config.config().widgets.first().checked()?;
        let mut model = AcquisitionModel::configured(&config, 0x7E8);
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for (sequence, value) in [90., 120., 95., f32::NAN, 100.].into_iter().enumerate() {
            let now = u64::try_from(sequence).checked()? * 100;
            let sample = Sample {
                value: Quantity::CoolantC(value),
                sequence: u64::try_from(sequence).checked()? + 1,
                received_at_ms: now,
                source: Source::Obd { ecu: 0x7E8, pid: 5 },
            };
            check_eq!(model.ingest_sample(sample, now).is_ok(), value.is_finite());
            let snapshot = model.snapshot();
            check_eq!(snapshot.mode(), DataMode::Vehicle);
            let reading = Reading::new(admitted, &snapshot, now);
            check_eq!(
                (reading.min, reading.max),
                (60., if sequence == 0 { 110. } else { 120. })
            );
            if !value.is_finite() {
                check!(reading.value.is_none());
            }
            let mut scene = scene(&config, &snapshot, now);
            scene.status = VehicleStatus::Data;
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            for (i, frame) in buffers.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(full.0 == frame.0);
            }
        }
        check!(model.mark_fault(SensorId::Water, Quality::TransportError, 501));
        check_eq!(Reading::new(admitted, &model.snapshot(), 501).value, None);
        check!(model.reset_statistics(1));
        check!(!model.reset_statistics(1));
        let reading = Reading::new(admitted, &model.snapshot(), 501);
        check_eq!((reading.min, reading.max), (60., 110.));
        check_eq!(reading.value, None);
        Ok(())
    }

    /// Public gauge drawing caps huge geometry before raster work and leaves tiny/unrepresentable regions untouched.
    ///
    /// # Errors
    /// Returns an error for excessive drawing work or incorrect small-region clipping.
    #[test]
    fn public_gauge_draw_caps_geometry_before_iteration_and_handles_tiny_regions() -> Result<(), String> {
        use dashboard_host_validation::widgets::gauge::{Reading, draw};
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        for kind in GaugeKind::ALL {
            for (point, size) in [
                (Point::new(i32::MAX, i32::MAX), Size::new(u32::MAX, u32::MAX)),
                (Point::zero(), Size::zero()),
                (Point::zero(), Size::new(19, 27)),
                (Point::new(10, 30), Size::new(u32::MAX, u32::MAX)),
            ] {
                let mut frame = AlignedFrame::boxed();
                draw(
                    &mut St7789Renderer::new(&mut frame.0),
                    kind,
                    Rectangle::new(point, size),
                    Reading {
                        peak: None,
                        min: -1.,
                        max: 3.,
                        value: Some(1.),
                    },
                    "-1000000.000",
                    false,
                    (colors::WHITE, colors::RED, colors::GRAY, colors::WHITE),
                );
                if size.width < 20 || point.x == i32::MAX {
                    check!(frame.0.iter().all(|byte| *byte == 0));
                } else {
                    for y in 0..240 {
                        for x in 0..320 {
                            if !(10..166).contains(&x) || !(30..228).contains(&y) {
                                check_eq!(
                                    frame.0.get((y * 320 + x) * 2..(y * 320 + x) * 2 + 2).checked()?,
                                    &[0, 0]
                                );
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Every applicable normal palette role contributes its chosen pixels while the neighboring half-screen stays
    /// untouched.
    ///
    /// # Errors
    /// Returns an error for an absent palette role or a write outside the cell.
    #[test]
    fn each_active_palette_role_has_its_own_pixels_without_leaking_from_the_cell() -> Result<(), String> {
        for role in ColorRole::ALL
            .into_iter()
            .filter(|role| !matches!(role, ColorRole::WarningForeground | ColorRole::WarningBackground))
        {
            let mut raw = default_config();
            raw.widgets.clear();
            let mut w = default_widget(
                if role == ColorRole::Peak {
                    Channel::Oil
                } else {
                    Channel::Boost
                },
                1,
                1,
                Placement {
                    column: 0,
                    row: 0,
                    span: Span::TwoByTwo,
                },
            );
            if w.channel == Channel::Boost.into() {
                w.advanced.secondary = Secondary::Psi;
            }
            w.display.graph = true;
            w.display.trend = true.into();
            w.display.average = true;
            w.display.extrema = true;
            if matches!(role, ColorRole::Gauge | ColorRole::Track | ColorRole::Ticks) {
                w.gauge.kind = GaugeKind::Circular;
            }
            let colour = if matches!(role, ColorRole::Background | ColorRole::Track) {
                Color::rgb(0, 0, 96)
            } else {
                Color(0x07E0)
            };
            role.set(&mut w.colors, colour);
            raw.widgets.push(w).checked()?;
            let config = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo();
            check!(model.ingest_batch([0.5; 8], 0));
            check!(model.ingest_batch([2.; 8], 2000));
            let now = if role == ColorRole::Peak {
                2001
            } else {
                check!(model.ingest_batch([1.5; 8], 4000));
                4100
            };
            let snapshot = model.snapshot();
            let mut frame = AlignedFrame::boxed();
            scene(&config, &snapshot, now).draw_cell(&mut St7789Renderer::new(&mut frame.0), 0);
            check!(
                frame
                    .0
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|pixel| *pixel == colour.0.to_be_bytes()),
                "missing {role:?}"
            );
            check!(
                frame
                    .0
                    .get(26 * 640..)
                    .checked()?
                    .as_chunks::<640>()
                    .0
                    .iter()
                    .all(|row| row[320..].iter().all(|byte| *byte == 0))
            );
        }
        Ok(())
    }

    /// Foreground-only warning phases, popup palette changes and stale expiry remain visible transitions and repair
    /// both buffers.
    ///
    /// # Errors
    /// Returns an error for a stale warning phase or overlay color.
    #[test]
    fn warning_foreground_only_phase_and_overlay_palette_change_repaint_both_buffers() -> Result<(), String> {
        use dashboard_host_validation::dashboard::Overlay;
        use dashboard_host_validation::view_state::WarningPager;
        let mut raw = default_config();
        raw.widgets.clear();
        raw.warnings.mode = WarningMode::ListThree;
        let mut w = default_widget(
            Channel::Oil,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::TwoByTwo,
            },
        );
        for role in ColorRole::ALL {
            role.set(&mut w.colors, Color(u16::MAX));
        }
        w.colors.background = Color(0xF800);
        w.colors.track = Color(0);
        w.colors.warning = WarningColors {
            foreground: Color(0),
            background: Color(0xF800),
        };
        w.warning.on_ms = 1;
        raw.widgets.push(w).checked()?;
        let config = validate(raw).checked()?;
        let mut changed_draft = config.config().clone();
        changed_draft.warning_colors.background = Color::rgb(0, 0, 96);
        let changed = validate(changed_draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        for at in [0, 1] {
            check!(model.ingest_batch([150.; 8], at));
        }
        let snapshot = model.snapshot();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut previous = None;
        for (theme, now, blink, popup) in [
            (&config, 1, false, false),
            (&config, 2, true, false),
            (&config, 3, true, true),
            (&changed, 4, true, true),
            (&changed, 5, false, false),
            (&changed, 4000, true, false),
        ] {
            let mut scene = scene(theme, &snapshot, now);
            scene.blink_on = blink;
            if popup {
                scene.overlay = WarningPager::new()
                    .select(theme, &snapshot, 1, now, blink)
                    .map(Overlay::warnings);
            }
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            if let Some(old) = previous {
                check!(
                    old != full.0.to_vec(),
                    "visible transition did not change pixels at {now}"
                );
            }
            previous = Some(full.0.to_vec());
            for (i, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == full.0);
            }
        }
        Ok(())
    }

    /// Canonical zero outside positive/negative ranges produces no reference marker, including affine Fahrenheit and
    /// expanded ranges.
    ///
    /// # Errors
    /// Returns an error for a zero marker outside the visible range.
    #[test]
    fn zero_reference_omits_positive_and_negative_seed_and_expanded_ranges() -> Result<(), String> {
        use dashboard_host_validation::presentation::Unit;
        use dashboard_host_validation::widgets::gauge::{Decorations, Paint, Reading, draw_decorated};
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        for kind in GaugeKind::ALL.into_iter().filter(|style| !style.is_numeric()) {
            for unit in [Unit::Celsius, Unit::Fahrenheit] {
                // Seed and expanded ranges, with Zero still outside in canonical units.
                for (lo, hi) in [(10., 20.), (5., 30.), (-20., -10.), (-30., -5.)] {
                    let render = |mode| {
                        let mut settings = AdvancedDisplay::for_channel(Channel::Water, false);
                        settings.reference_mode = mode;
                        let mut frame = AlignedFrame::boxed();
                        draw_decorated(
                            &mut St7789Renderer::new(&mut frame.0),
                            kind,
                            Rectangle::new(Point::new(10, 30), Size::new(100, 80)),
                            Reading {
                                min: unit.value(lo, 14.7),
                                max: unit.value(hi, 14.7),
                                value: None,
                                peak: None,
                            },
                            "--",
                            false,
                            Paint {
                                colors: (colors::WHITE, colors::RED, colors::GRAY, colors::WHITE),
                                decorations: Some(Decorations {
                                    settings: &settings,
                                    unit,
                                    stoich: 14.7,
                                    peak_color: colors::YELLOW,
                                }),
                            },
                        );
                        frame
                    };
                    check!(
                        render(ReferenceMode::Zero).0 == render(ReferenceMode::Off).0,
                        "Zero must be omitted {kind:?}/{unit:?}/{lo}/{hi}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Changed formatted text still invalidates both buffers when the gauge's quantized indicator level stays
    /// identical.
    ///
    /// # Errors
    /// Returns an error for old digits retained at an unchanged gauge level.
    #[test]
    fn same_raster_level_with_changed_text_still_repaints_both_buffers() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        let w = raw.widgets.first_mut().checked()?;
        w.gauge.kind = GaugeKind::Horizontal;
        w.gauge.min = -1.;
        w.gauge.max = 10.;
        w.gauge.expand = false;
        w.display.decimals = 3;
        w.display.extrema = false;
        w.advanced.peak_mode = PeakSelection::Off;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut level = None;
        let mut previous = None;
        for (now, value) in [(0, 1.000), (1, 1.001)] {
            check!(model.ingest_batch([value; 8], now));
            let snapshot = model.snapshot();
            let scene = scene(&config, &snapshot, now);
            let current = scene.gauge_reading(0).checked()?.level();
            if now != 0 {
                check_eq!(level, current);
            }
            level = current;
            let mut full = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            if let Some(prior) = previous.as_ref() {
                check!(&full.0[..] != prior);
            }
            for (slot, frame) in buffers.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene);
                check_eq!(redraw.cells, 1);
                check!(full.0 == frame.0);
            }
            previous = Some(full.0.to_vec());
        }
        Ok(())
    }

    /// Append the `rect` crop of `cell` to `golden` in row order.
    /// Name optional evidence by gauge `kind`, cell `span` and sample time `now` in ms.
    ///
    /// # Errors
    /// Returns an invalid run or optional evidence I/O failure after any earlier output.
    fn record_cell(
        golden: &mut Vec<u8>,
        cell: &AlignedFrame,
        rect: PixelRect,
        kind: GaugeKind,
        span: Span,
        now: u64,
    ) -> Result<(), String> {
        let mut pixels = Vec::new();
        for y in rect.y..rect.y.checked_add(rect.height).checked()? {
            for x in rect.x..rect.x.checked_add(rect.width).checked()? {
                pixels.push(cell.pixel(usize::from(x), usize::from(y)));
            }
        }
        golden.extend_from_slice(&rle_pixels(&pixels)?);
        if let Some(output) = env::var_os("GAUGE_EVIDENCE_DIR") {
            use std::io::Write as _;
            let directory = path::PathBuf::from(output);
            fs::create_dir_all(&directory).checked()?;
            let mut file = fs::File::create(directory.join(format!("{kind:?}-{span:?}-{now}.ppm"))).checked()?;
            write!(file, "P6\n{} {}\n255\n", rect.width, rect.height).checked()?;
            for pixel in pixels {
                file.write_all(&Color(pixel).rgb888()).checked()?;
            }
        }
        Ok(())
    }

    /// Return the configured boost gauge `kind` and its pixel rectangle for tile `span`.
    ///
    /// # Errors
    /// Returns invalid color bands, placement, widget capacity or configuration errors.
    fn marker_fixture(
        kind: GaugeKind,
        span: Span,
    ) -> Result<(ValidatedConfig, PixelRect), String> {
        let mut raw = default_config();
        raw.widgets.clear();
        let mut w = default_widget(
            Channel::Boost,
            1,
            1,
            Placement {
                column: 2,
                row: 0,
                span,
            },
        );
        w.gauge.kind = kind;
        w.display.average = false;
        w.display.extrema = false;
        w.display.graph = false;
        w.advanced.smoothing_ms = 5000;
        w.advanced.peak_mode = PeakSelection::Maximum;
        w.advanced.reference_mode = ReferenceMode::Manual;
        w.advanced.reference = 1.;
        w.advanced
            .set_bands(&[
                Band::new(-1., 0., Color(0x07E0), "LOW").checked()?,
                Band::new(0., 1., Color(0x07FF), "MID").checked()?,
                Band::new(1., 3., Color(0xF81F), "HIGH").checked()?,
            ])
            .checked()?;
        let rect = w.placement.rect().checked()?;
        raw.widgets.push(w).checked()?;
        let config = validate(raw).checked()?;
        Ok((config, rect))
    }
    /// Return a configured oil tile at `span` with a distinct background and rapid warning.
    ///
    /// # Errors
    /// Returns invalid widget capacity or configuration errors.
    fn background_fixture(span: Span) -> Result<ValidatedConfig, String> {
        let mut raw = default_config();
        raw.widgets.clear();
        let mut draft = default_widget(
            Channel::Oil,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span,
            },
        );
        draft.colors.background = Color::rgb(0, 16, 32);
        draft.warning.on_ms = 1;
        raw.widgets.push(draft).checked()?;
        let config = validate(raw).checked()?;
        Ok(config)
    }
}
