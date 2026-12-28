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
//! Orientation resolution and portrait raster contracts across widgets, diagnostics, overlays and startup artwork.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
#[path = "redraw/evidence.rs"]
pub mod evidence;
#[cfg(test)]
mod tests {
    //! Orientation resolution and portrait raster contracts across widgets, diagnostics, overlays and startup artwork.
    use std::{env, fs, path};

    use dashboard_config::{GaugeKind, Geometry, Orientation, Span, default_config, validate};
    use dashboard_core::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_core::alarms::RuleIndex;
    use dashboard_core::configured_scene::{Layout, portrait_content_layout};
    use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    use dashboard_core::display::St7789Renderer;
    use dashboard_core::pages::Page;
    use dashboard_core::render::FpsMode;
    use dashboard_core::samples::SensorId;
    use dashboard_core::startup::*;
    use dashboard_core::vehicle_status::VehicleStatus;
    use dashboard_host_validation::{AlignedFrame, colors};
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a synthetic 10ms Demo scene borrowing `config` view 1 and `snapshot`, with config-fault header and
    /// extreme FPS text.
    fn scene<'scene>(
        config: &'scene dashboard_config::ValidatedConfig,
        snapshot: &'scene DashboardSnapshot,
    ) -> DashboardScene<'scene> {
        DashboardScene {
            readings: None,
            layout: Layout::new(config, 1, true),
            measurements: snapshot,
            status: VehicleStatus::Demo,
            now_ms: 10,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Combined,
            fps_instant: 9999.,
            fps_average: 9999.,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        }
    }

    /// Startup phase overrides win; Dashboard uses its view while diagnostics/invalid view IDs inherit device
    /// orientation.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn orientation_policy_includes_phase_override_and_invalid_view_fallback() -> Result<(), String> {
        let mut config = default_config();
        config.orientation = Orientation::Portrait;
        config.views.first_mut().checked()?.orientation = Some(Orientation::LandscapeInverted);
        let profile = StartupProfile {
            status_orientation: Some(Orientation::PortraitInverted),
            splash_orientation: Some(Orientation::Landscape),
            ..StartupProfile::DEFAULT
        };
        for page in [Page::Dashboard, Page::Debug, Page::Logs] {
            check_eq!(
                screen_orientation(&config, profile, Phase::Status, page, 1),
                Orientation::PortraitInverted
            );
            check_eq!(
                screen_orientation(&config, profile, Phase::Splash, page, 1),
                Orientation::Landscape
            );
        }
        check_eq!(
            screen_orientation(&config, profile, Phase::Dashboard, Page::Dashboard, 1),
            Orientation::LandscapeInverted
        );
        for page in [Page::Debug, Page::Logs] {
            check_eq!(
                screen_orientation(&config, profile, Phase::Dashboard, page, 1),
                Orientation::Portrait
            );
        }
        check_eq!(
            screen_orientation(&config, profile, Phase::Dashboard, Page::Dashboard, 255),
            Orientation::Portrait
        );
        Ok(())
    }

    /// Compact portrait layout keeps primary digits and graph height while every nonempty text/history lane stays
    /// disjoint and bounded.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn compact_numeric_lanes_keep_primary_and_history_with_maximum_warning_content() -> Result<(), String> {
        let bounds = Rectangle::new(Point::new(2, 248), Size::new(116, 70));
        for strings in [
            [
                "-123.000",
                "-14.123 PSI",
                "AVG -123.000",
                "MIN -123.000",
                "MAX 123.000",
                "E85.00 EST",
            ],
            [
                "-1000000.000",
                "-1000000.000 PSI",
                "AVG -1000000.000",
                "MIN -1000000.000",
                "MAX 1000000.000",
                "E85.00 EST",
            ],
        ] {
            let lanes = portrait_content_layout(bounds, strings, 2, true, true, 0, true);
            check!(lanes.text[0].size.height >= 8);
            check!(lanes.graph.size.height.saturating_sub(7 + 4) >= 5);
            let all: Vec<_> = lanes
                .text
                .into_iter()
                .chain([lanes.graph])
                .filter(|region| region.size.height > 0)
                .collect();
            for (i, left_rect) in all.iter().enumerate() {
                check_eq!(
                    left_rect.intersection(&bounds),
                    *left_rect,
                    "lane outside widget: {left_rect:?}"
                );
                for right_rect in all.iter().skip(i + 1) {
                    check!(
                        left_rect.intersection(right_rect).size == Size::zero(),
                        "overlap {left_rect:?}/{right_rect:?}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Portrait history retains visible curve variation independently of duration glyphs across spans, crowded metadata
    /// and latched warnings.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_numeric_history_keeps_curve_variation_separate_from_duration() -> Result<(), String> {
        use dashboard_config::{Color, ControlAction, GraphRange};
        use dashboard_core::samples::SensorId;
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for crowded in [false, true] {
                for warning in [false, true] {
                    let mut raw = default_config();
                    raw.orientation = Orientation::Portrait;
                    raw.history_seconds[0] = 10;
                    raw.widgets.truncate(1);
                    raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
                    let widget = raw.widgets.first_mut().checked()?;
                    widget.gauge.kind = GaugeKind::Numeric;
                    widget.placement.column = 0;
                    widget.placement.row = if span == Span::TwoByTwo { 2 } else { 3 };
                    widget.placement.span = span;
                    widget.display.graph = true;
                    widget.display.graph_range = GraphRange::Auto;
                    widget.display.average = crowded;
                    widget.display.extrema = crowded;
                    widget.display.trend = crowded.into();
                    widget.colors.graph = Color(0x07FF);
                    widget.warning.enabled = warning;
                    widget.warning.trigger = 0.5;
                    widget.warning.clear = 0.2;
                    widget.warning.on_ms = 100;
                    widget.warning.advanced.latch = warning;
                    let config = validate(raw).checked()?;
                    let mut model = AcquisitionModel::demo_configured(&config);
                    for step in 0_u8..=100 {
                        let now = u64::from(step) * 100;
                        let value = 1. + f32::from(step.checked_rem(21).checked()?) / 10.;
                        check!(model.ingest_batch([value, 90., 95., 80., 30., 700., 13.8, 1.], now));
                        model.tick(now);
                    }
                    let snapshot = model.snapshot();
                    let eligibility = snapshot.warning_eligibility(RuleIndex::new(0).checked()?, 10_000);
                    check_eq!(eligibility.latched, warning);
                    let history = snapshot.sensor(SensorId::Boost).history();
                    check_eq!(history.count(), 60);
                    let (min, max) = history.bounds().checked()?;
                    check!(max - min > 1.);
                    let mut scene = scene(&config, &snapshot);
                    scene.now_ms = 10_000;
                    let admitted = config.config().widgets.first().checked()?;
                    let rect = admitted.placement.rect_in(Geometry::Portrait).checked()?;
                    let interior = Rectangle::new(
                        Point::new(i32::from(rect.x) + 2, i32::from(rect.y) + 2),
                        Size::new(u32::from(rect.width) - 4, u32::from(rect.height) - 4),
                    );
                    let text = scene.configured_text(0).checked()?;
                    let lanes = portrait_content_layout(
                        interior,
                        text.0.each_ref().map(AsRef::as_ref),
                        u32::from(warning),
                        true,
                        true,
                        0,
                        admitted.shows_trend(),
                    );
                    check!(lanes.fits, "metadata does not fit {span:?}/{crowded}/{warning}");
                    let graph = lanes.graph;
                    let mut frame = AlignedFrame::boxed();
                    scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait));
                    graph_pixels(&frame, graph, span, crowded, warning)?;
                }
            }
        }
        Ok(())
    }

    /// All portrait gauge/span/option combinations retain primary pixels in the last row and match full renders on both
    /// buffers.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn every_portrait_gauge_span_flags_draws_bottom_row_and_matches_retained() -> Result<(), String> {
        for kind in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                for flags in 0_u8..32 {
                    let mut raw = default_config();
                    raw.orientation = Orientation::Portrait;
                    raw.views.first_mut().checked()?.name = "12345678901234".try_into().checked()?;
                    check_eq!(raw.widgets.remove(0).id, 1);
                    raw.widgets.truncate(1);
                    let widget = raw.widgets.first_mut().checked()?;
                    widget.gauge.kind = kind;
                    widget.label = if span == Span::OneByOne {
                        "ABCDEFGHIJKL"
                    } else {
                        "ABCDEFGHIJKLMNOPQRSTUVWX"
                    }
                    .try_into()
                    .checked()?;
                    widget.placement.column = 0;
                    widget.placement.row = if span == Span::TwoByTwo { 2 } else { 3 };
                    widget.placement.span = span;
                    widget.display.graph = flags & 1 != 0;
                    widget.display.average = flags & 2 != 0;
                    widget.display.extrema = flags & 4 != 0;
                    widget.display.trend = (flags & 8 != 0).into();
                    widget.display.afr = (flags & 16 != 0).into();
                    widget.advanced.readout = if widget.display.afr.enabled() {
                        dashboard_config::Readout::LambdaAndAfr
                    } else {
                        dashboard_config::Readout::Lambda
                    };
                    widget.display.decimals = 3;
                    widget.colors.value = dashboard_config::Color(0x07E0);
                    let config = validate(raw).checked()?;
                    let mut model = AcquisitionModel::demo_configured(&config);
                    check!(model.ingest_batch([1.2, 90., 95., 80., 30., 700., 13.8, 1.], 0));
                    let snapshot = model.snapshot();
                    let scene = scene(&config, &snapshot);
                    let mut full = AlignedFrame::boxed();
                    scene.draw_full(&mut St7789Renderer::with_geometry(&mut full.0, Geometry::Portrait));
                    let rect = config
                        .config()
                        .widgets
                        .first()
                        .checked()?
                        .placement
                        .rect_in(Geometry::Portrait)
                        .checked()?;
                    check!(
                        full.0
                            .get(usize::from(rect.y) * 480..)
                            .checked()?
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .any(|point| point == [0x07, 0xE0]),
                        "missing primary {kind:?}/{span:?}/{flags}"
                    );
                    let mut cache = DashboardCache::new();
                    for buffer in 0..2 {
                        let mut retained = AlignedFrame::boxed();
                        check!(
                            cache
                                .draw(
                                    &mut St7789Renderer::with_geometry(&mut retained.0, Geometry::Portrait),
                                    buffer,
                                    &scene
                                )
                                .clear
                        );
                        check!(full.0 == retained.0);
                        check!(!cache.prepare_in(buffer, &scene, Geometry::Portrait).clear);
                        check!(cache.prepare_in(buffer, &scene, Geometry::Landscape).clear);
                    }
                }
            }
        }
        Ok(())
    }

    /// Each cooperative portrait Debug row paints only its own 7-pixel text band and remains visible.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_debug_keeps_every_cooperative_row_visible() -> Result<(), String> {
        use dashboard_core::debug_view::{DebugData, DebugLine, DebugPage};
        let data = DebugData::default();
        let map = dashboard_config::ControlMap::default();
        let page = DebugPage::new(&data, &map);
        for (index, line) in DebugLine::ALL.into_iter().enumerate() {
            let mut frame = AlignedFrame::boxed();
            page.draw_line(
                &mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait),
                line,
            );
            let y = 4 + index * 9;
            check!(
                frame
                    .0
                    .get(y * 480..(y + 7) * 480)
                    .checked()?
                    .iter()
                    .any(|byte| *byte != 0),
                "missing {line:?}"
            );
            check!(frame.0.get(..y * 480).checked()?.iter().all(|byte| *byte == 0));
            check!(frame.0.get((y + 7) * 480..).checked()?.iter().all(|byte| *byte == 0));
        }
        Ok(())
    }

    /// Actual nonblack popup bounds are centered on 240x320 for reset, view and critical feedback.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_popups_are_centered_on_actual_frame() -> Result<(), String> {
        use dashboard_core::widgets::*;
        /// Draws a maximum-length view-name popup into portrait target `display`.
        fn draw_view_test(display: &mut St7789Renderer<'_>) { draw_view_popup(display, "12345678901234"); }
        /// Draws the visible-phase oil critical popup into portrait target `display`.
        fn draw_critical_test(display: &mut St7789Renderer<'_>) { draw_critical_popup(display, SensorId::Oil, true); }
        for kind in 0_i32..3_i32 {
            let mut frame = AlignedFrame::boxed();
            let mut target = St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait);
            match kind {
                0_i32 => draw_reset_popup(&mut target),
                1_i32 => draw_view_test(&mut target),
                _ => draw_critical_test(&mut target),
            }
            let positions: Vec<_> = frame
                .0
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .enumerate()
                .filter(|&(_, point)| point != [0, 0])
                .map(|(i, _)| {
                    Ok((
                        i32::try_from(i.checked_rem(240).checked()?).checked()?,
                        i32::try_from(i.checked_div(240).checked()?).checked()?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let left = positions.iter().map(|point| point.0).min().checked()?;
            let right = positions.iter().map(|point| point.0).max().checked()?;
            let top = positions.iter().map(|point| point.1).min().checked()?;
            let bottom = positions.iter().map(|point| point.1).max().checked()?;
            check!((left + right - 239).abs() <= 1_i32);
            check!((top + bottom - 319).abs() <= 1_i32);
        }
        Ok(())
    }

    /// All procedural portrait themes animate by elapsed time, repeat at 2000ms and remain still under reduced motion.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_startup_themes_preserve_time_and_quiet_frames() -> Result<(), String> {
        let facts = StartupFacts {
            vehicle: VehicleStatus::Demo,
            config_ok: true,
            settings_loaded: true,
            configured_sources: 8,
        };
        for theme in StartupTheme::ALL {
            let point = StartupProfile {
                theme,
                ..StartupProfile::DEFAULT
            };
            let render = |time, reduced| {
                let mut frame = AlignedFrame::boxed();
                draw(
                    &mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait),
                    Phase::Splash,
                    point,
                    time,
                    reduced,
                    facts,
                );
                frame
            };
            check!(render(0, false).0 != render(350, false).0, "{theme:?}");
            check!(render(0, false).0 == render(2000, false).0);
            check!(render(0, true).0 == render(u64::MAX, true).0);
        }
        Ok(())
    }

    /// Legacy fallback with no samples retains a primary unavailable marker in every portrait cell.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_fallback_missing_samples_keep_primary_marker_in_every_cell() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let model = AcquisitionModel::demo();
        let snapshot = model.snapshot();
        let mut scene = scene(&config, &snapshot);
        scene.layout = None;
        let mut frame = AlignedFrame::boxed();
        scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait));
        for slot in 0..8 {
            let top = usize::from(Geometry::Portrait.row_edge(slot >> 1_u8).checked()?) + 9;
            let bottom = top + 25;
            let x = usize::from(slot & 1) * 120;
            check!(
                {
                    let mut visible = false;
                    for y in top..bottom {
                        visible |= frame
                            .0
                            .get((y * 240 + x + 5) * 2..(y * 240 + x + 115) * 2)
                            .checked()?
                            .iter()
                            .any(|byte| *byte != 0);
                    }
                    visible
                },
                "missing primary slot{slot}"
            );
        }
        Ok(())
    }

    /// Portrait Logs preserves twelve complete 40-character messages plus the latest fault against an independent glyph
    /// oracle.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_logs_preserve_twelve_complete_messages_and_fault() -> Result<(), String> {
        use dashboard_core::logging::{Level, LogStore};
        use dashboard_core::logging_view::LogPage;
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_4X6;
        use embedded_graphics::text::Text;
        let store = LogStore::<CriticalSectionRawMutex>::new();
        let message = "0123456789012345678901234567890123456789";
        store.push(Level::Fault, 0, format_args!("{message}"));
        for n in 0..12 {
            store.push(Level::Info, n + 1, format_args!("{message}"));
        }
        let page = LogPage::capture(&store, None);
        let mut frame = AlignedFrame::boxed();
        page.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait));
        for row in 0_i32..=12_i32 {
            let y = if row == 0_i32 {
                28_i32
            } else {
                44_i32 + (row - 1_i32) * 20_i32
            };
            let mut expected = AlignedFrame::boxed();
            check_eq!(
                Text::new(message, Point::new(52, y), MonoTextStyle::new(&FONT_4X6, colors::WHITE))
                    .draw(&mut St7789Renderer::with_geometry(&mut expected.0, Geometry::Portrait))
                    .map(|cursor| cursor.y),
                Ok(y)
            );
            for line in y - 5_i32..y + 2_i32 {
                let start = (usize::try_from(line).checked()? * 240 + 52) * 2;
                let end = (usize::try_from(line).checked()? * 240 + 212) * 2;
                check_eq!(
                    frame.0.get(start..end).checked()?,
                    expected.0.get(start..end).checked()?,
                    "message clipped row{row}"
                );
            }
        }
        Ok(())
    }

    /// Raw/RLE custom assets reject opposite geometry before touching pixels and decode exact red pixels when
    /// dimensions match.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn custom_asset_geometry_mismatch_leaves_frame_untouched() -> Result<(), String> {
        use dashboard_config::startup_asset::*;
        for geometry in Geometry::ALL {
            for rle in [false, true] {
                let payload = if rle {
                    let mut payload = Vec::new();
                    for _ in 0..geometry.height() {
                        payload.extend_from_slice(&(0x8000 | (geometry.width() - 1)).to_le_bytes());
                        payload.extend_from_slice(&[0xF8, 0]);
                    }
                    payload
                } else {
                    [0xF8_u8, 0].repeat(Geometry::PIXELS)
                };
                let mut bytes = vec![0; 52];
                bytes.get_mut(..8).checked()?.copy_from_slice(MAGIC);
                bytes.get_mut(8..10).checked()?.copy_from_slice(&2_u16.to_le_bytes());
                bytes.get_mut(10..12).checked()?.copy_from_slice(&32_u16.to_le_bytes());
                bytes
                    .get_mut(16..18)
                    .checked()?
                    .copy_from_slice(&geometry.width().to_le_bytes());
                bytes
                    .get_mut(18..20)
                    .checked()?
                    .copy_from_slice(&geometry.height().to_le_bytes());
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
                let length = u32::try_from(bytes.len()).checked()?;
                bytes.get_mut(12..16).checked()?.copy_from_slice(&length.to_le_bytes());
                let crc = asset_crc32(&bytes).checked()?;
                bytes.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
                let asset = Asset::parse(&bytes).checked()?;
                let mut frame = AlignedFrame::boxed();
                let wrong = if geometry == Geometry::Portrait {
                    Geometry::Landscape
                } else {
                    Geometry::Portrait
                };
                check_eq!(
                    draw_custom_in(asset, 0, true, false, wrong, &mut frame.0),
                    Err(AssetError::Pixels)
                );
                check!(frame.0.iter().all(|byte| *byte == 0));
                draw_custom_in(asset, 0, true, false, geometry, &mut frame.0).checked()?;
                check!(
                    frame
                        .0
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .all(|pixel| pixel == [0xF8, 0])
                );
            }
        }
        Ok(())
    }

    /// Independent portrait cardinal-point pixels keep Turbo housing concentric with its blades and gold hub.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_turbo_ring_is_concentric_with_blades_and_hub() -> Result<(), String> {
        let mut frame = AlignedFrame::boxed();
        draw(
            &mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait),
            Phase::Splash,
            StartupProfile {
                theme: StartupTheme::Turbo,
                ..StartupProfile::DEFAULT
            },
            0,
            false,
            StartupFacts {
                vehicle: VehicleStatus::Demo,
                config_ok: true,
                settings_loaded: true,
                configured_sources: 8,
            },
        );

        // Designed compressor center (160,123) maps to (120,152). The 114px
        // housing maps to 85px with the same center as the inlet and gold hub.
        let ink = (1_u16 << 11_i32) | (3 << 5_i32) | 5;
        for (x, y) in [
            (120_i32, 110_i32),
            (78_i32, 152_i32),
            (162_i32, 152_i32),
            (120_i32, 194_i32),
        ] {
            check_eq!(portrait_pixel(&frame, x, y)?, ink, "housing cardinal point ({x},{y})");
        }
        let gold = (31_u16 << 11_i32) | (43 << 5_i32) | 5;
        check_eq!(portrait_pixel(&frame, 120, 152)?, gold);
        Ok(())
    }

    /// Portrait oil peak highlight appears in its configured color and vanishes exactly 750ms later without a new
    /// sample.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn portrait_peak_highlight_is_visible_and_expires() -> Result<(), String> {
        let mut raw = default_config();
        raw.orientation = Orientation::Portrait;
        *raw.widgets.first_mut().checked()? = raw
            .widgets
            .iter()
            .find(|w| w.channel == dashboard_config::Channel::Oil.into())
            .checked()?
            .clone();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.placement.column = 0;
        raw.widgets.first_mut().checked()?.placement.row = 0;
        raw.widgets.first_mut().checked()?.display.extrema = true;
        raw.widgets.first_mut().checked()?.colors.peak = dashboard_config::Color(0xF81F);
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        check!(model.ingest_batch([1., 90., 95., 80., 30., 700., 13.8, 1.], 0));
        check!(model.ingest_batch([1., 100., 95., 80., 30., 700., 13.8, 1.], 1));
        let snapshot = model.snapshot();
        let mut scene = scene(&config, &snapshot);
        let mut frame = AlignedFrame::boxed();
        scene.now_ms = 1;
        scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait));
        check!(
            frame
                .0
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .any(|point| point == [0xF8, 0x1F])
        );
        scene.now_ms = 751;
        scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait));
        check!(
            !frame
                .0
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .any(|point| point == [0xF8, 0x1F])
        );
        Ok(())
    }

    /// When `ORIENTATION_ART_EVIDENCE` names an existing directory, writes status/original-five-theme portrait PPMs at
    /// 350ms.
    ///
    /// Otherwise returns without output; write errors may leave partially replaced files.
    ///
    /// # Errors
    /// Returns the first invalid orientation fixture, export error or rendering mismatch.
    #[test]
    fn startup_portrait_visual_evidence() -> Result<(), String> {
        let Some(directory) = env::var_os("ORIENTATION_ART_EVIDENCE") else {
            return Ok(());
        };
        for (name, phase, theme) in [
            ("status", Phase::Status, StartupTheme::Aezakmi),
            ("aezakmi", Phase::Splash, StartupTheme::Aezakmi),
            ("turbo", Phase::Splash, StartupTheme::Turbo),
            ("sanic", Phase::Splash, StartupTheme::Sanic),
            ("boost-bro", Phase::Splash, StartupTheme::BoostBro),
            ("where-lambo", Phase::Splash, StartupTheme::WhereLambo),
        ] {
            let mut frame = AlignedFrame::boxed();
            draw(
                &mut St7789Renderer::with_geometry(&mut frame.0, Geometry::Portrait),
                phase,
                StartupProfile {
                    theme,
                    status: StartupStatus::Detailed,
                    ..StartupProfile::DEFAULT
                },
                350,
                false,
                StartupFacts {
                    vehicle: VehicleStatus::Demo,
                    config_ok: true,
                    settings_loaded: true,
                    configured_sources: 8,
                },
            );
            let mut ppm = b"P6\n240 320\n255\n".to_vec();
            for pixel in frame.0.as_chunks::<2>().0.iter().copied() {
                let value = u16::from_be_bytes([pixel[0], pixel[1]]);
                ppm.extend_from_slice(&super::evidence::rgb888(value)?);
            }
            fs::write(path::PathBuf::from(&directory).join(format!("{name}.ppm")), ppm).checked()?;
        }
        Ok(())
    }

    /// Return the RGB565 pixel at portrait coordinates `x` and `y` in `frame`.
    ///
    /// # Errors
    /// Returns an error for coordinates outside the 240 by 320 panel.
    fn portrait_pixel(
        frame: &AlignedFrame,
        x: i32,
        y: i32,
    ) -> Result<u16, String> {
        check!(
            (0_i32..240_i32).contains(&x) && (0_i32..320_i32).contains(&y),
            "outside portrait frame ({x},{y})"
        );
        let offset = usize::try_from(y)
            .checked()?
            .checked_mul(240)
            .checked()?
            .checked_add(usize::try_from(x).checked()?)
            .checked()?;
        Ok(u16::from_be_bytes(*frame.0.as_chunks::<2>().0.get(offset).checked()?))
    }
    /// Check `graph` in `frame` for `span`, `crowded` metadata and `warning` visibility.
    ///
    /// # Errors
    /// Returns invalid coordinates, missing variation, or a difference from the independent duration label.
    fn graph_pixels(
        frame: &AlignedFrame,
        graph: Rectangle,
        span: Span,
        crowded: bool,
        warning: bool,
    ) -> Result<(), String> {
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_4X6;
        use embedded_graphics::pixelcolor::Rgb565;
        use embedded_graphics::text::{Alignment, Text, TextStyleBuilder};

        let width = i32::try_from(graph.size.width).checked()?;
        let bottom = graph
            .top_left
            .y
            .checked_add(i32::try_from(graph.size.height).checked()?)
            .checked()?;
        let right = graph.top_left.x.checked_add(width).checked()?;
        let mut curve_rows = 0_usize;
        // The seven duration rows cannot make a flat curve pass.
        for y in graph.top_left.y..bottom.checked_sub(7).checked()? {
            for x in graph.top_left.x..right {
                if portrait_pixel(frame, x, y)? == 0x07FF {
                    curve_rows = curve_rows.checked_add(1).checked()?;
                    break;
                }
            }
        }
        check!(
            curve_rows >= 3,
            "flat history: {curve_rows} rows, {span:?}/{crowded}/{warning}"
        );
        let mut label = AlignedFrame::boxed();
        check_eq!(
            Text::with_text_style(
                "10s",
                Point::new(
                    graph
                        .top_left
                        .x
                        .checked_add(width.checked_div(2).checked()?)
                        .checked()?,
                    bottom.checked_sub(1).checked()?
                ),
                MonoTextStyle::new(&FONT_4X6, Rgb565::new(0, 63, 31)),
                TextStyleBuilder::new().alignment(Alignment::Center).build(),
            )
            .draw(&mut St7789Renderer::with_geometry(&mut label.0, Geometry::Portrait))
            .map(|cursor| cursor.y),
            Ok(bottom.checked_sub(1).checked()?)
        );
        let mut label_pixels = 0_usize;
        for y in bottom.checked_sub(7).checked()?..bottom {
            for x in graph.top_left.x..right {
                let expected = portrait_pixel(&label, x, y)? == 0x07FF;
                label_pixels = label_pixels.checked_add(usize::from(expected)).checked()?;
                check_eq!(
                    portrait_pixel(frame, x, y)? == 0x07FF,
                    expected,
                    "duration overlaps curve"
                );
            }
        }
        check!(label_pixels > 0);
        Ok(())
    }
}
