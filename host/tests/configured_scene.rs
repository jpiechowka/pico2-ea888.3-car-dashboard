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
//! Configured widget text/layout and retained framebuffer parity against independent glyph, geometry and full-render
//! oracles.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Configured widget text/layout and retained framebuffer parity against independent glyph, geometry and
    //! full-render oracles.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::configured_scene::{Layout, fitted_font, widget_text};
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::{Quality, SensorId};
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::widgets::cell_text::CellText;
    use dashboard_host_validation::{AlignedFrame, colors};

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Returns a mixed gauge, numeric and four-cylinder fixture in `orientation`
    /// with `decimals` fractional digits for the boost readout.
    ///
    /// # Errors
    /// Returns a missing default widget, exhausted placement or validation error.
    fn staged_configuration(
        orientation: Orientation,
        decimals: u8,
    ) -> Result<ValidatedConfig, String> {
        let mut raw = default_config();
        raw.orientation = orientation;
        raw.widgets.truncate(2);
        let boost = raw.widgets.first_mut().checked()?;
        boost.gauge.kind = GaugeKind::Circular;
        boost.display.decimals = decimals;
        raw.widgets
            .push(default_ignition_widget(
                3,
                1,
                Placement {
                    column: 0,
                    row: 1,
                    span: Span::TwoByOne,
                },
            ))
            .checked()?;
        validate(raw).checked()
    }

    /// Every retained header and dirty widget checkpoint uses one coherent set of
    /// readings, including signed zero, unavailability, stale samples and recovery.
    ///
    /// # Errors
    /// Returns an error on an admission, visible pixel, activation count or invalid-buffer mismatch.
    #[test]
    fn staged_header_and_cell_pixels_follow_fresh_full_render() -> Result<(), String> {
        use dashboard_host_validation::presentation::PresentationState;
        use embassy_futures::{block_on, yield_now};
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for (decimals, orientation) in (0_u8..).zip(Orientation::ALL) {
            let config = staged_configuration(orientation, decimals)?;
            let geometry = orientation.geometry();
            let mut model = AcquisitionModel::demo_configured(&config);
            let mut presentation = PresentationState::new();
            let mut cache = DashboardCache::new();
            for (now, value, fps) in [
                (0, None, f32::NAN),
                (100, Some(-0.0), -0.0),
                (101, Some(0.0), 0.0),
                (200, Some(-0.005), f32::INFINITY),
                (300, Some(1.25), 9999.0),
                (301, None, 10_000.0),
                (10_000, None, -1.0),
                (10_100, Some(2.0), 60.5),
            ] {
                if let Some(reading) = value {
                    check!(model.ingest_batch([reading, 90., 95., 80., 30., 700., 13., 1.], now));
                    check!(model.ingest_ignition_demo([-2.125, -0.0, -0.0001, 0.0], now));
                }
                let snapshot = model.snapshot();
                let prepared = presentation.prepare(&config, &snapshot, 1, now, false);
                for readings in [None, Some(&prepared)] {
                    let scene = DashboardScene {
                        readings,
                        layout: Layout::new(&config, 1, now == 301),
                        measurements: &snapshot,
                        now_ms: now,
                        status: VehicleStatus::Demo,
                        blink_on: now == 300,
                        boost_psi: false,
                        fps_mode: FpsMode::Combined,
                        fps_instant: fps,
                        fps_average: 58.2,
                        backgrounds: [colors::BLACK; 8],
                        overlay: (now == 300).then_some(Overlay::Reset),
                    };
                    scene.draw_full(&mut St7789Renderer::with_geometry(&mut reference.0, geometry));
                    for (buffer, frame) in frames.iter_mut().enumerate() {
                        let mut target = St7789Renderer::with_geometry(&mut frame.0, geometry);
                        let mut yields = 0_usize;
                        block_on(cache.draw_staged(&mut target, buffer, &scene, async || {
                            yields = yields.strict_add(1);
                            yield_now().await;
                        }));
                        if now == 0 && readings.is_none() {
                            check_eq!(yields, 4, "header and three widgets");
                        } else if readings.is_some() {
                            check_eq!(yields, 1, "same data, one header checkpoint");
                        } else {
                            check!((1..=4).contains(&yields), "header plus at most three occupied slots");
                        }
                        check!(frame.0 == reference.0, "{orientation:?} {now}ms buffer {buffer}");
                    }
                }
            }
        }
        Ok(())
    }

    /// Cancel independently at every possible suspension, including after the last
    /// cell but before the popup. A fresh retry must repaint a poisoned page in full.
    ///
    /// # Errors
    /// Returns an error if cancellation consumes the prepared identity, if retry
    /// omits the foreground, or if an untracked buffer borrows another frame's keys.
    #[test]
    fn cancelled_staged_draw_invalidates_only_its_own_frame() -> Result<(), String> {
        use core::future::{Future as _, pending};
        use core::mem::size_of_val;
        use core::pin::pin;
        use core::task::{Context, Poll, Waker};

        use embassy_futures::block_on;
        let mut frame = AlignedFrame::boxed();
        let mut reference = AlignedFrame::boxed();
        let mut untouched = AlignedFrame::boxed();
        for orientation in Orientation::ALL {
            let config = staged_configuration(orientation, 2)?;
            let geometry = orientation.geometry();
            let snapshot = AcquisitionModel::demo_configured(&config).snapshot();
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(&config, 1, false),
                measurements: &snapshot,
                now_ms: 0,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Instant,
                fps_instant: f32::NAN,
                fps_average: f32::NAN,
                backgrounds: [colors::BLACK; 8],
                overlay: Some(Overlay::BoostUnit(false)),
            };
            scene.draw_full(&mut St7789Renderer::with_geometry(&mut reference.0, geometry));
            let mut cache = DashboardCache::new();
            let mut other = St7789Renderer::with_geometry(&mut untouched.0, geometry);
            block_on(cache.draw_staged(&mut other, 1, &scene, async || {}));
            for stop in 1_usize..=4 {
                cache.invalidate(0);
                let mut count = 0_usize;
                {
                    let mut target = St7789Renderer::with_geometry(&mut frame.0, geometry);
                    let draw = cache.draw_staged(&mut target, 0, &scene, async || {
                        count = count.strict_add(1);
                        if count == stop {
                            pending::<()>().await;
                        }
                    });
                    check!(
                        size_of_val(&draw) < size_of::<CellText>(),
                        "the staged future must not carry even one duplicated cell: {} bytes",
                        size_of_val(&draw)
                    );
                    check_eq!(pin!(draw).poll(&mut Context::from_waker(Waker::noop())), Poll::Pending);
                }
                check_eq!(count, stop);
                frame.0.fill(0xB6);
                let mut target = St7789Renderer::with_geometry(&mut frame.0, geometry);
                block_on(cache.draw_staged(&mut target, 0, &scene, async || {}));
                check!(frame.0 == reference.0, "{orientation:?} cancellation at {stop}");
                check_eq!(cache.prepare_in(1, &scene, geometry).cells, 0);
            }
            frame.0.fill(0x51);
            let mut invalid = St7789Renderer::with_geometry(&mut frame.0, geometry);
            block_on(cache.draw_staged(&mut invalid, usize::MAX, &scene, async || {}));
            check!(frame.0 == reference.0, "untracked buffer {orientation:?}");
        }
        Ok(())
    }

    /// External damage clips remain authoritative over the widget gutter,
    /// border, text, history and gauge primitives for every admitted span.
    ///
    /// # Errors
    /// Returns an error if any pixel differs from the same clipped full widget crop.
    #[test]
    fn configured_content_respects_nested_external_clips() -> Result<(), String> {
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        let mut complete = AlignedFrame::boxed();
        let mut clipped = AlignedFrame::boxed();
        for kind in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                let mut raw = default_config();
                raw.widgets.truncate(1);
                let widget = raw.widgets.first_mut().checked()?;
                widget.placement.span = span;
                widget.gauge.kind = kind;
                let config = validate(raw).checked()?;
                let mut model = AcquisitionModel::demo_configured(&config);
                check!(model.ingest_batch([-1.0; 8], 0));
                check!(model.ingest_batch([1.0; 8], 2000));
                let snapshot = model.snapshot();
                let scene = DashboardScene {
                    readings: None,
                    layout: Layout::new(&config, 1, false),
                    measurements: &snapshot,
                    now_ms: 2000,
                    status: VehicleStatus::Demo,
                    blink_on: false,
                    boost_psi: false,
                    fps_mode: FpsMode::Off,
                    fps_instant: 0.,
                    fps_average: 0.,
                    backgrounds: [colors::BLACK; 8],
                    overlay: None,
                };
                complete.0.fill(0x5C);
                scene.draw_cell(&mut St7789Renderer::new(&mut complete.0), 0);
                let limits = Rectangle::new(Point::new(0, 27), Size::new(152, 187));
                for window in [
                    Rectangle::new(Point::new(1, 21), Size::new(40, 100)),
                    Rectangle::new(Point::new(42, 30), Size::new(180, 218)),
                    Rectangle::new(Point::new(0, 27), Size::new(79, 1)),
                    Rectangle::new(Point::new(90, 2), Size::new(16, 5)),
                ] {
                    clipped.0.fill(0x5C);
                    let mut display = St7789Renderer::new(&mut clipped.0);
                    scene.draw_cell(&mut display.clipped(&limits).clipped(&window), 0);
                    let visible = limits.intersection(&window);
                    for (row, old) in complete.0.as_chunks::<640>().0.iter().enumerate() {
                        let start = row.strict_mul(640);
                        let observed = clipped.0.get(start..start.strict_add(640)).checked()?;
                        let y = i32::try_from(row).checked()?;
                        if !visible.rows().contains(&y) {
                            check!(observed.iter().all(|byte| *byte == 0x5C));
                            continue;
                        }
                        let left = usize::try_from(visible.columns().start).checked()?.strict_mul(2);
                        let right = usize::try_from(visible.columns().end).checked()?.strict_mul(2);
                        check_eq!(
                            observed.get(left..right),
                            old.get(left..right),
                            "{kind:?} {span:?} row {row}"
                        );
                        check!(observed.get(..left).checked()?.iter().all(|byte| *byte == 0x5C));
                        check!(observed.get(right..).checked()?.iter().all(|byte| *byte == 0x5C));
                    }
                }
            }
        }
        Ok(())
    }

    /// Config-fault transitions preserve mode/title/FPS lanes and repaint both headers against independent glyph
    /// positions.
    ///
    /// # Errors
    /// Returns an error for a stale mode, title, fault or FPS lane.
    #[test]
    fn configuration_fault_keeps_mode_visible_and_repairs_both_headers() -> Result<(), String> {
        use dashboard_host_validation::samples::DataMode;
        use dashboard_host_validation::vehicle_status::VehicleStatus;
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_6X10;
        use embedded_graphics::prelude::*;
        use embedded_graphics::text::Text;

        let mut raw = default_config();
        raw.views.first_mut().checked()?.name = "12345678901234".try_into().checked()?;
        let config = validate(raw).checked()?;
        for (mode, status, label) in [
            (DataMode::Demo, VehicleStatus::Demo, "DEMO"),
            (DataMode::Vehicle, VehicleStatus::Raw, "RAW ONLY"),
            (DataMode::Vehicle, VehicleStatus::ResetRequired, "RESET REQ"),
        ] {
            let mut snapshot = AcquisitionModel::demo().snapshot();
            snapshot.set_mode(mode);
            let mut cache = DashboardCache::new();
            let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            let mut full = AlignedFrame::boxed();
            let mut normal = AlignedFrame::boxed();
            let mut expected = AlignedFrame::boxed();
            for fault in [false, true, false] {
                let scene = DashboardScene {
                    readings: None,
                    layout: Layout::new(&config, 1, fault),
                    measurements: &snapshot,
                    now_ms: 0,
                    status,
                    blink_on: false,
                    boost_psi: false,
                    fps_mode: FpsMode::Combined,
                    fps_instant: 9999.0,
                    fps_average: 9999.0,
                    backgrounds: [colors::BLACK; 8],
                    overlay: None,
                };
                scene.draw_full(&mut St7789Renderer::new(&mut full.0));
                let mut oracle = St7789Renderer::new(&mut expected.0);
                oracle.clear(colors::RED).checked()?;
                let style = MonoTextStyle::new(&FONT_6X10, colors::WHITE);
                // Independent glyph/position oracle, not a second call to the header.
                check_eq!(
                    Text::new(label, Point::new(4, if fault { 10 } else { 17 }), style)
                        .draw(&mut oracle)
                        .map(|cursor| cursor.y),
                    Ok(if fault { 10_i32 } else { 17_i32 })
                );
                if fault {
                    check_eq!(
                        Text::new("CONFIG!", Point::new(4, 22), style)
                            .draw(&mut oracle)
                            .map(|cursor| cursor.y),
                        Ok(22_i32)
                    );
                } else {
                    normal.0.copy_from_slice(&full.0[..]);
                }
                for y in 0..26 {
                    let start = y * 320 * 2;
                    check_eq!(
                        full.0.get(start..start + 64 * 2).checked()?,
                        expected.0.get(start..start + 64 * 2).checked()?,
                        "status lane {mode:?}, fault={fault}, row={y}"
                    );
                    check_eq!(
                        full.0.get(start + 64 * 2..start + 320 * 2).checked()?,
                        normal.0.get(start + 64 * 2..start + 320 * 2).checked()?,
                        "title/FPS changed"
                    );
                }
                for (buffer, frame) in buffers.iter_mut().enumerate() {
                    let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                    check!(redraw.header, "fault transition did not dirty buffer {buffer}");
                    check!(frame.0 == full.0, "fault header differs on buffer {buffer}");
                    check!(!cache.prepare(buffer, &scene).header);
                }
            }
        }
        Ok(())
    }

    /// Compact stock widgets reserve secondary content selectively so primary measurements retain space.
    ///
    /// # Errors
    /// Returns an error for an obscured primary value on a small widget.
    #[test]
    fn default_small_widgets_prioritize_the_primary_measurement() -> Result<(), String> {
        let config = default_config();
        let lambda = &config.widgets.get(1).checked()?.display;
        check!(lambda.afr.enabled() && lambda.graph);
        check!(!lambda.average && !lambda.extrema && !lambda.trend.enabled());
        check!(!config.widgets.first().checked()?.display.graph && !config.widgets.first().checked()?.display.average);
        Ok(())
    }

    /// Actual primary white-pixel heights grow by at least 2x/3x in wider/taller widgets independently of font
    /// metadata.
    ///
    /// # Errors
    /// Returns an error for a missed increase in primary digit size.
    #[test]
    fn wider_and_taller_widgets_use_visibly_larger_primary_digits() -> Result<(), String> {
        // Count the vertical extent of actual white pixels in the primary lane,
        // independently of the renderer's font selection or reported metrics.
        let mut heights = Vec::new();
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            let mut raw = default_config();
            raw.widgets.truncate(1);
            let widget = raw.widgets.first_mut().checked()?;
            widget.placement.span = span;
            widget.display.decimals = 1;
            widget.display.graph = false;
            widget.display.average = false;
            widget.display.extrema = false;
            widget.display.trend = false.into();
            let config = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo();
            check!(model.ingest_batch([1.7, 90.0, 90.0, 80.0, 30.0, 700.0, 13.8, 1.0], 0));
            let snapshot = model.snapshot();
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(&config, 1, false),
                measurements: &snapshot,
                now_ms: 0,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            let mut frame = AlignedFrame::boxed();
            scene.draw_full(&mut St7789Renderer::new(&mut frame.0));
            // The first connected run of nonempty rows after the label is the number.
            let mut started = false;
            let mut height = 0_i32;
            for y in 41..230 {
                let white = (3..(usize::from(span.columns()) * 80 - 3)).any(|x| {
                    let offset = (y * 320 + x) * 2;
                    frame.0.get(offset..offset + 2) == Some(&[255, 255][..])
                });
                if !white && started {
                    break;
                }
                if white {
                    started = true;
                    height += 1_i32;
                }
            }
            heights.push(height);
        }
        let &[compact, wide, tall] = heights.as_slice() else {
            return Err("expected three widget heights".into());
        };
        check!(compact >= 15_i32, "compact digits missing: {heights:?}");
        check!(wide >= compact * 2_i32, "wide digits were not enlarged: {heights:?}");
        check!(tall >= compact * 3_i32, "tall digits were not enlarged: {heights:?}");
        Ok(())
    }

    /// Digit-width/font-fit transitions and unit toggles erase stale glyphs in both retained buffers, matching complete
    /// renders.
    ///
    /// # Errors
    /// Returns an error for old glyphs retained across a size transition.
    #[test]
    fn growing_and_shrinking_digits_repair_both_buffers_across_fit_thresholds() -> Result<(), String> {
        use dashboard_host_validation::widgets::value_text::fit_value;
        use embedded_graphics::geometry::Size;
        for (span, values) in [
            (Span::TwoByOne, [99.9, 100.0, 99.9, -100.0, 0.0]),
            (Span::TwoByTwo, [9.9, 10.0, 9.9, -10.0, 0.0]),
        ] {
            let mut raw = default_config();
            raw.widgets.truncate(1);
            let w = raw.widgets.first_mut().checked()?;
            w.placement.span = span;
            w.display.decimals = 1;
            w.display.graph = false;
            w.display.extrema = false;
            w.display.average = false;
            w.display.trend = false.into();
            let config = validate(raw).checked()?;
            let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            let mut reference = AlignedFrame::boxed();
            let mut cache = DashboardCache::new();
            let mut sizes = Vec::new();
            for (step, value) in values.into_iter().enumerate() {
                let mut model = AcquisitionModel::demo();
                check!(model.ingest_batch(
                    [value, 90.0, 90.0, 80.0, 30.0, 700.0, 13.8, 1.0],
                    u64::try_from(step).checked()?
                ));
                let snapshot = model.snapshot();
                let CellText(text) = widget_text(
                    config.config().widgets.first().checked()?,
                    &snapshot,
                    u64::try_from(step).checked()?,
                    false,
                    config.stoich(),
                    &config.config().fuel,
                );
                sizes.push(
                    fit_value(
                        &text[0],
                        Size::new(156, if span == Span::TwoByOne { 79 } else { 186 }),
                        if span == Span::TwoByOne { 2 } else { 3 },
                    )
                    .checked()?
                    .size
                    .height,
                );
                for psi in [false, true, false] {
                    let scene = DashboardScene {
                        readings: None,
                        layout: Layout::new(&config, 1, false),
                        measurements: &snapshot,
                        now_ms: u64::try_from(step).checked()?,
                        status: VehicleStatus::Demo,
                        blink_on: false,
                        boost_psi: psi,
                        fps_mode: FpsMode::Off,
                        fps_instant: 0.0,
                        fps_average: 0.0,
                        backgrounds: [colors::BLACK; 8],
                        overlay: None,
                    };
                    scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
                    for (slot, frame) in buffers.iter_mut().enumerate() {
                        let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene);
                        redraw::check(redraw, &scene);
                        check!(frame.0 == reference.0, "{span:?}, {value}, PSI={psi}, buffer={slot}");
                    }
                }
            }
            check!(
                sizes.first().checked()? > sizes.get(1).checked()?,
                "fit threshold not exercised: {sizes:?}"
            );
            check_eq!(sizes.first().checked()?, sizes.get(2).checked()?);
        }
        Ok(())
    }

    /// Extreme bounded text fits measured lanes; invalid lambda values never produce a numeric equivalent AFR.
    ///
    /// # Errors
    /// Returns an error for a clipped extreme value or numeric AFR from invalid lambda.
    #[test]
    fn extreme_text_stays_measurable_and_invalid_lambda_has_no_numeric_afr() -> Result<(), String> {
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::prelude::*;
        use embedded_graphics::text::Text;
        for text in ["-1000000.000C", "14503800.000", "--", "0.800"] {
            for width in [76, 156] {
                for height in [12, 19, 32] {
                    let font = fitted_font(text, width, height);
                    let bounds = Text::new(text, Point::zero(), MonoTextStyle::new(font, colors::WHITE)).bounding_box();
                    check!(
                        bounds.size.width + 2 <= width && bounds.size.height + 2 <= height,
                        "{text}: {width}x{height}"
                    );
                }
            }
        }
        let config = validate(default_config()).checked()?;
        for lambda in [-1.0, 0.0, 0.0001, 1000.0] {
            let mut model = AcquisitionModel::demo();
            check!(model.ingest_batch([1.0, 90.0, 90.0, 80.0, 30.0, 700.0, 13.8, lambda], 0));
            let snapshot = model.snapshot();
            let CellText(text) = widget_text(
                config.config().widgets.get(1).checked()?,
                &snapshot,
                0,
                false,
                config.stoich(),
                &config.config().fuel,
            );
            check_eq!(text[1], "AFR --");
        }
        Ok(())
    }

    /// Exact configured strings honor decimal precision, physical/fixed units, optional statistics and explicit fuel
    /// stoichiometry.
    ///
    /// # Errors
    /// Returns an error for a precision, unit, flag or fuel conversion mismatch.
    #[test]
    fn configured_text_respects_precision_units_flags_and_fuel_scale() -> Result<(), String> {
        let mut draft = default_config();
        draft.fuel = Fuel::Stoichiometric { ratio: 14.0 };
        let config = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.234, 90.0, 95.0, 80.0, -3.5, 750.0, 13.8, 0.8], 0));
        let snapshot = model.snapshot();
        let lambda = config.config().widgets.get(1).checked()?;
        let CellText(text) = widget_text(lambda, &snapshot, 0, false, config.stoich(), &config.config().fuel);
        check_eq!(text[0], "0.800");
        check_eq!(text[1], "AFR 11.20");
        check_eq!(text[5], "S 14.00");
        let mut boost = config.config().widgets.first().checked()?.clone();
        boost.display.decimals = 3;
        boost.advanced.secondary = Secondary::Bar;
        let CellText(bar) = widget_text(&boost, &snapshot, 0, false, config.stoich(), &config.config().fuel);
        let CellText(psi) = widget_text(&boost, &snapshot, 0, true, config.stoich(), &config.config().fuel);
        check_eq!(bar[0], "1.234");
        check_eq!(psi[0], "17.898");
        check!(psi[1].ends_with("BAR"));
        boost.display.average = false;
        boost.display.extrema = false;
        let CellText(simple) = widget_text(&boost, &snapshot, 0, false, config.stoich(), &config.config().fuel);
        check!(simple[2..].iter().all(|lane| lane.is_empty()));
        Ok(())
    }

    /// The oil peak highlight's 750ms elapsed deadline invalidates its cell without a new snapshot.
    ///
    /// # Errors
    /// Returns an error for a peak highlight surviving its deadline.
    #[test]
    fn peak_highlight_expires_on_elapsed_time_without_a_new_sample() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 0.8], 0));
        check!(model.ingest_batch([1.0, 100.0, 95.0, 80.0, 30.0, 750.0, 13.8, 0.8], 1));
        let snapshot = model.snapshot();
        let mut scene = DashboardScene {
            readings: None,
            layout: Layout::new(&config, 1, false),
            measurements: &snapshot,
            now_ms: 1,
            status: VehicleStatus::Demo,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut cache = DashboardCache::new();
        check!(cache.prepare(0, &scene).clear);
        scene.now_ms = 751;
        check!(cache.prepare(0, &scene).cells & (1 << 4_i32) != 0);
        Ok(())
    }

    /// Blend assumptions remain labeled estimates; AFR-only changes, stale expiry and faults repair both retained
    /// buffers.
    ///
    /// # Errors
    /// Returns an error for an incorrect blend label or stale AFR digits.
    #[test]
    fn blend_percentage_is_explicit_and_afr_only_changes_repaint_both_buffers() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 0.8002], 0));
        for percent in [0.0, 5.5, 100.0] {
            let mut draft = default_config();
            draft.fuel = Fuel::ethanol_blend(Blend {
                percent,
                ..Blend::illustrative()
            });
            let config = validate(draft).checked()?;
            let CellText(text) = widget_text(
                config.config().widgets.get(1).checked()?,
                &model.snapshot(),
                0,
                false,
                config.stoich(),
                &config.config().fuel,
            );
            check_eq!(text[5].as_str(), format!("E{percent:.2} EST"));
        }
        let config = validate(default_config()).checked()?;
        let first = model.snapshot();
        check!(model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 0.8004], 1));
        let second = model.snapshot();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for (snapshot, now) in [(&first, 0), (&second, 1), (&second, 502)] {
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(&config, 1, false),
                measurements: snapshot,
                now_ms: now,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                check!(redraw.cells & (1 << 1_i32) != 0, "lambda failed to repaint at {now}");
                check!(frame.0 == reference.0);
            }
        }
        for quality in [Quality::InvalidPayload, Quality::Unsupported, Quality::TransportError] {
            check!(model.mark_fault(SensorId::Lambda, quality, 600));
            let snapshot = model.snapshot();
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(&config, 1, false),
                measurements: &snapshot,
                now_ms: 600,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == reference.0);
            }
        }
        Ok(())
    }

    /// Alternating buffers match full renders through named views, spans, holes, overlays and config faults, then
    /// settle clean.
    ///
    /// # Errors
    /// Returns an error for any difference from a full redraw after a scene change.
    #[test]
    fn both_buffers_match_full_redraw_for_spans_holes_views_overlays_and_options() -> Result<(), String> {
        let mut draft = default_config();
        draft
            .views
            .push(View {
                id: 2,
                name: "12345678901234".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        for (id, channel, column, span) in [
            (20, Channel::Lambda, 0, Span::TwoByTwo),
            (21, Channel::Egt, 2, Span::TwoByOne),
        ] {
            let mut widget = default_widget(channel, id, 2, Placement { column, row: 0, span });
            widget.label = "123456789012345678901234".try_into().checked()?;
            widget.display.average = true;
            widget.display.extrema = true;
            draft.widgets.push(widget).checked()?;
        }
        let config = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo();
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for step in 0_u8..16 {
            let now = u64::from(step) * 2000;
            check!(model.ingest_batch(
                [1.5, 90.0, 95.0, 80.0, -3.5, 1500.0, 13.8, {
                    let offset = f32::from(step) * 0.001;
                    0.8 + offset
                }],
                now,
            ));
            let snapshot = model.snapshot();
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(
                    &config,
                    if step.checked_rem(4).checked()? < 2 { 1 } else { 2 },
                    step == 11,
                ),
                measurements: &snapshot,
                now_ms: now,
                status: VehicleStatus::Demo,
                blink_on: step.is_multiple_of(2),
                boost_psi: step.is_multiple_of(3),
                fps_mode: FpsMode::Combined,
                fps_instant: 72.3,
                fps_average: 69.9,
                backgrounds: [colors::BLACK; 8],
                overlay: (step.is_multiple_of(5)).then_some(Overlay::Reset),
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            let buffer = usize::from(step & 1);
            let redraw = cache.draw(
                &mut St7789Renderer::new(&mut buffers.get_mut(buffer).checked()?.0),
                buffer,
                &scene,
            );
            redraw::check(redraw, &scene);
            check!(
                buffers.get_mut(buffer).checked()?.0 == reference.0,
                "retained differs on step {step}"
            );
            let clean = cache.prepare(buffer, &scene);
            check!(!clean.clear && !clean.header && clean.cells == 0 && !clean.overlay);
        }
        check!(Layout::new(&config, 255, false).is_none());
        Ok(())
    }

    /// Every channel/span/option combination at the lower-right boundary preserves all pixels above/left of its
    /// independent grid bounds.
    ///
    /// # Errors
    /// Returns an error for a pixel drawn beyond the declared span.
    #[test]
    fn every_span_and_display_option_stays_inside_its_declared_rectangle() -> Result<(), String> {
        use embedded_graphics::pixelcolor::Rgb565;
        use embedded_graphics::prelude::*;
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([9.999, -99.9, 1999.0, 2000.0, -99.0, 1999.9, 65.535, 9.999], 0));
        let snapshot = model.snapshot();
        let mut frame = AlignedFrame::boxed();
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for channel in Channel::ALL {
                for flags in 0_i32..32_i32 {
                    let mut draft = default_config();
                    draft.widgets.clear();
                    let column = 4 - span.columns();
                    let row = 2 - span.rows();
                    let mut widget = default_widget(channel, 99, 1, Placement { column, row, span });
                    widget.label = "X"
                        .repeat(usize::from(span.columns()) * 12)
                        .as_str()
                        .try_into()
                        .checked()?;
                    widget.display.decimals = 3;
                    widget.display.graph = flags & 1_i32 != 0_i32;
                    widget.display.average = flags & 2_i32 != 0_i32;
                    widget.display.extrema = flags & 4_i32 != 0_i32;
                    widget.display.trend = (flags & 8_i32 != 0_i32).into();
                    widget.display.afr = (channel == Channel::Lambda && flags & 16_i32 != 0_i32).into();
                    if channel == Channel::Lambda {
                        widget.advanced.readout = if widget.display.afr.enabled() {
                            Readout::LambdaAndAfr
                        } else {
                            Readout::Lambda
                        };
                    }
                    draft.widgets.push(widget).checked()?;
                    let config = validate(draft).checked()?;
                    let scene = DashboardScene {
                        readings: None,
                        layout: Layout::new(&config, 1, false),
                        measurements: &snapshot,
                        now_ms: 0,
                        status: VehicleStatus::Demo,
                        blink_on: true,
                        boost_psi: flags & 1_i32 != 0_i32,
                        fps_mode: FpsMode::Off,
                        fps_instant: 0.0,
                        fps_average: 0.0,
                        backgrounds: [colors::BLACK; 8],
                        overlay: None,
                    };
                    let mut display = St7789Renderer::new(&mut frame.0);
                    display.clear(Rgb565::BLUE).checked()?;
                    scene.draw_cell(&mut display, 0);
                    // Independent 4x2 mapping, not Placement::rect as the oracle.
                    let (left, top) = (usize::from(column) * 80, 26 + usize::from(row) * 107);
                    for y in 0..240 {
                        for x in 0..320 {
                            if x < left || y < top {
                                check_eq!(
                                    frame.0.get((y * 320 + x) * 2..).checked()?.get(..2).checked()?,
                                    &[0, 31],
                                    "neighbor touched: {channel:?} {span:?} flags {flags}, {x},{y}"
                                );
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Switching legacy/configured/empty scenes and reusing IDs with changed options cannot retain stale pixels in
    /// either buffer.
    ///
    /// # Errors
    /// Returns an error for stale cells after clearing a view or reusing its ID.
    #[test]
    fn cache_repairs_empty_views_and_reused_ids_with_changed_options() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.2, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 0.8002], 0));
        let snapshot = model.snapshot();
        let mut configs = vec![validate(default_config()).checked()?];
        let mut changed = default_config();
        changed.widgets.get_mut(1).checked()?.display.afr = false.into();
        changed.widgets.get_mut(1).checked()?.advanced.readout = Readout::Lambda;
        changed.widgets.get_mut(1).checked()?.display.graph = false;
        changed.widgets.get_mut(1).checked()?.label = "RENAMED".try_into().checked()?;
        configs.push(validate(changed).checked()?);
        let mut empty = default_config();
        empty.widgets.clear();
        configs.push(validate(empty).checked()?);
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for selection in [None, Some(2), Some(0), Some(1), None, Some(2), Some(0)] {
            let scene = DashboardScene {
                readings: None,
                layout: selection
                    .map(|index| Layout::new(configs.get(index).checked()?, 1, false).checked())
                    .transpose()?,
                measurements: &snapshot,
                now_ms: 0,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in buffers.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == reference.0, "repair failed for selection {selection:?}");
            }
        }
        Ok(())
    }
}
