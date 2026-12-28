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
//! Independent warning-badge pixel oracle across gauge styles, spans, orientations and retained buffers.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
#[path = "redraw/evidence.rs"]
pub mod evidence;
#[cfg(test)]
mod tests {
    //! Independent warning-badge pixel oracle across gauge styles, spans, orientations and retained buffers.
    use std::{env, fs, path};

    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::alarms::{RuleIndex, Status};
    use dashboard_host_validation::configured_scene::Layout;
    use dashboard_host_validation::control_session::ControlSession;
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::pages::Page;
    use dashboard_host_validation::presentation::PresentationState;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::{Quality, SensorId};
    use dashboard_host_validation::status_led::{PresentedLed, PresentedScene};
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::view_state::WarningPager;
    use dashboard_host_validation::warning_state::{WarningFeedback, WarningRequests};
    use dashboard_host_validation::{AlignedFrame, colors};
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::mono_font::ascii::FONT_4X6;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::pixelcolor::raw::RawU16;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    use embedded_graphics::text::Text;

    use super::checks::{Checked as _, check, check_eq};

    /// Ingests canonical boost `value` in bar with fixed healthy companion channels into `model` at `now` ms.
    /// Advances quality/alarms to the same time; returns an error if the batch is rejected.
    ///
    /// # Errors
    /// Returns an error for a rejected boost sample batch.
    fn sample(
        model: &mut AcquisitionModel<&ValidatedConfig>,
        value: f32,
        now: u64,
    ) -> Result<(), String> {
        check!(model.ingest_batch([value, 90., 95., 80., 30., 700., 13.8, 1.], now));
        model.tick(now);
        Ok(())
    }

    /// Returns a validated boost widget with gauge `kind`, tile `span` and every display feature enabled.
    ///
    /// `advanced` enables latching, five-second snooze and reachable acknowledgment; returns an error for invalid
    /// fixtures.
    ///
    /// # Errors
    /// Returns an error for a missing boost widget or rejected warning configuration.
    fn fixture(
        kind: GaugeKind,
        span: Span,
        advanced: bool,
    ) -> Result<ValidatedConfig, String> {
        let mut config = default_config();
        config.widgets.truncate(1);
        let w = config.widgets.first_mut().checked()?;
        w.placement.span = span;
        w.gauge.kind = kind;
        w.display.average = true;
        w.display.extrema = true;
        w.display.trend = true.into();
        w.display.graph = true;
        w.advanced.reference_mode = ReferenceMode::Manual;
        w.advanced.reference = 1.;
        w.advanced
            .set_bands(&[
                Band::new(-1., 0., Color(0x07E0), "LOW").checked()?,
                Band::new(0., 1., Color(0x07FF), "MID").checked()?,
                Band::new(1., 3., Color(0xF81F), "HIGH").checked()?,
            ])
            .checked()?;
        w.warning.enabled = true;
        w.warning.trigger = 2.;
        w.warning.clear = 1.;
        w.warning.on_ms = 100;
        w.warning.off_ms = 100;
        w.warning.advanced.latch = advanced;
        w.warning.advanced.snooze_s = if advanced { 5 } else { 0 };
        if advanced {
            config.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        }
        validate(config).checked()
    }

    /// Presents and acknowledges the current warning in `model` using configuration `config` at `now` ms.
    ///
    /// `requests` supplies acknowledgment identity and observes acceptance. Returns controls showing accepted feedback.
    /// Fails without eligible attention or if one-rule acceptance changes raw sensors/rule status.
    ///
    /// # Errors
    /// Returns an error for a missing eligible warning, rejected acknowledgment or changed raw state.
    fn acknowledge(
        config: &ValidatedConfig,
        model: &mut AcquisitionModel<&ValidatedConfig>,
        now: u64,
        requests: &mut WarningRequests,
    ) -> Result<ControlSession, String> {
        let snapshot = model.snapshot();
        let mut pager = WarningPager::new();
        let page = pager
            .select(config, &snapshot, 1, now, true)
            .ok_or("missing attention page")?;
        let scene = PresentedScene::capture(
            config,
            &snapshot,
            Page::Dashboard,
            1,
            Some(Overlay::warnings(page)),
            now,
        );
        let mut presented = PresentedLed::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check!(presented.submit(token, scene));
        check!(presented.complete(token));
        let command = requests.request_presented(presented.warning()).checked()?;
        let mut controls = ControlSession::new(config, FpsMode::Combined, false);
        controls.warning_feedback(WarningFeedback::Pending, now);
        let before = model.snapshot();
        check_eq!(model.apply_warning_command(command, now).accepted, 1);
        let after = model.snapshot();
        check_eq!(before.sensors(), after.sensors(), "ack changed raw statistics");
        check_eq!(
            before.rule_status_at(RuleIndex::new(0).checked()?, now),
            after.rule_status_at(RuleIndex::new(0).checked()?, now)
        );
        check_eq!(requests.observe(&after), Some(WarningFeedback::Accepted));
        controls.warning_feedback(WarningFeedback::Accepted, now);
        check!(controls.overlay(config).is_some());
        Ok(controls)
    }

    /// Independent full-render oracle compared against both retained framebuffers.
    struct RasterCheck {
        /// Retained scene identity for each physical buffer.
        cache: DashboardCache,
        /// Two independently dirty RGB565 framebuffers reused through the scenario.
        buffers: [Box<AlignedFrame>; 2],
        /// Prepared display values, separate from immutable acquisition evidence.
        presentation: PresentationState,
    }
    impl RasterCheck {
        /// Returns empty cache/presentation state and two black aligned buffers.
        fn new() -> Self {
            Self {
                cache: DashboardCache::new(),
                buffers: [AlignedFrame::boxed(), AlignedFrame::boxed()],
                presentation: PresentationState::new(),
            }
        }

        /// Checks `snapshot` under `config` at `now` ms against complete and retained render paths.
        /// `marker` is the expected badge text; empty skips its glyph oracle. `stale` adds the quality line;
        /// `steady` requires identical pixels in both blink phases. Mutates cache/presentation/buffers only.
        /// Fails on raster/quality/raw-data drift or optional `WIDGET_WARNING_EVIDENCE` PPM output failure.
        ///
        /// # Errors
        /// Returns an error for badge, raster or quality drift or a failed optional PPM write.
        fn check(
            &mut self,
            config: &ValidatedConfig,
            snapshot: &DashboardSnapshot,
            now: u64,
            marker: &str,
            stale: bool,
            steady: bool,
        ) -> Result<(), String> {
            let geometry = config.config().orientation.geometry();
            let portrait = geometry == Geometry::Portrait;
            let before = *snapshot;
            let readings = self.presentation.prepare(config, snapshot, 1, now, false);
            let mut previous = None;
            for blink_on in [false, true] {
                let scene = DashboardScene {
                    readings: Some(&readings),
                    layout: Layout::new(config, 1, false),
                    measurements: snapshot,
                    status: VehicleStatus::Demo,
                    now_ms: now,
                    blink_on,
                    boost_psi: false,
                    fps_mode: FpsMode::Combined,
                    fps_instant: 0.,
                    fps_average: 0.,
                    backgrounds: [colors::BLACK; 8],
                    overlay: None,
                };
                let mut full = AlignedFrame::boxed();
                scene.draw_full(&mut St7789Renderer::with_geometry(&mut full.0, geometry));
                if let Some(prior) = previous.as_ref() {
                    if steady {
                        check_eq!(&full.0[..], prior, "snoozed tile blinked at {now}");
                    }
                    if !steady && snapshot.rule_status_at(RuleIndex::new(0).checked()?, now) == Status::Active {
                        check!(&full.0[..] != prior, "ordinary attention stopped blinking at {now}");
                    }
                }
                if !marker.is_empty() {
                    badge(config, snapshot, now, marker, stale, &full)?;
                }
                for (buffer, frame) in self.buffers.iter_mut().enumerate() {
                    let changed = frame.0 != full.0;
                    let redraw = self.cache.draw(
                        &mut St7789Renderer::with_geometry(&mut frame.0, geometry),
                        buffer,
                        &scene,
                    );
                    if changed {
                        check!(redraw.cells & 1 != 0, "visible state missed buffer{buffer} at{now}");
                    }
                    check!(frame.0 == full.0, "retained mismatch buffer{buffer} at{now}");
                    check_eq!(self.cache.prepare_in(buffer, &scene, geometry).cells, 0);
                }
                // Diagnostic/raw fallback must use the same query and palette as
                // the prepared path when smoothing is off, including unavailable.
                let raw_scene = DashboardScene {
                    readings: None,
                    ..scene
                };
                let mut raw = AlignedFrame::boxed();
                raw_scene.draw_full(&mut St7789Renderer::with_geometry(&mut raw.0, geometry));
                check!(raw.0 == full.0);
                if !portrait
                    && !blink_on
                    && !marker.is_empty()
                    && matches!(now, 3400 | 3901 | 4000 | 5100 | 5500 | 10700)
                    && let Some(directory) = env::var_os("WIDGET_WARNING_EVIDENCE")
                {
                    let mut ppm = b"P6\n320 240\n255\n".to_vec();
                    for pixel in full.0.as_chunks::<2>().0 {
                        let rgb = u16::from_be_bytes([pixel[0], pixel[1]]);
                        ppm.extend_from_slice(&super::evidence::rgb888(rgb)?);
                    }
                    let widget = config.config().widgets.first().checked()?;
                    fs::write(
                        path::PathBuf::from(directory)
                            .join(format!("{:?}-{:?}-{now}.ppm", widget.gauge.kind, widget.placement.span)),
                        ppm,
                    )
                    .checked()?;
                }
                previous = Some(full.0.to_vec());
            }
            check_eq!(before, *snapshot, "drawing mutated raw snapshot");
            Ok(())
        }
    }

    /// Every style/span/orientation preserves full acknowledgment, snooze and stale-latch badges in both buffers.
    ///
    /// # Errors
    /// Returns an error for a missing or clipped retained warning badge.
    #[test]
    fn acknowledged_snoozed_and_stale_latch_badges_fit_every_style_span_and_both_buffers() -> Result<(), String> {
        for orientation in [Orientation::Landscape, Orientation::Portrait] {
            for kind in GaugeKind::ALL {
                for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                    let mut raw = fixture(kind, span, true)?.config().clone();
                    raw.orientation = orientation;
                    if orientation == Orientation::Portrait {
                        raw.widgets.first_mut().checked()?.placement.row = if span == Span::TwoByTwo { 2 } else { 3 };
                    }
                    let config = validate(raw).checked()?;
                    let mut model = AcquisitionModel::demo_configured(&config);
                    let mut raster = RasterCheck::new();
                    let mut requests = WarningRequests::new();
                    sample(&mut model, 3., 0)?;
                    raster.check(&config, &model.snapshot(), 0, "", false, false)?;
                    sample(&mut model, 3., 100)?;
                    raster.check(&config, &model.snapshot(), 100, "LATCHED", false, false)?;
                    let mut controls = acknowledge(&config, &mut model, 100, &mut requests)?;
                    // Feedback has expired; continuously admitted fresh samples preserve the episode.
                    for now in (200..=3400).step_by(100) {
                        sample(&mut model, 3., now)?;
                    }
                    let mut pager = WarningPager::new();
                    controls.expire_feedback(3400);
                    check!(controls.overlay(&config).is_none());
                    check!(pager.select(&config, &model.snapshot(), 1, 3400, true).is_none());
                    raster.check(&config, &model.snapshot(), 3400, "ACTIVE ACK SNOOZE", false, true)?;
                    model.tick(3901);
                    check_eq!(model.snapshot().quality(SensorId::Boost, 3901), Quality::Stale);
                    raster.check(&config, &model.snapshot(), 3901, "LATCH ACK SNOOZE", true, true)?;
                    check!(model.mark_fault(SensorId::Boost, Quality::TransportError, 4000));
                    check_eq!(model.snapshot().value_at(SensorId::Boost, 4000), None);
                    check_eq!(
                        model.snapshot().rule_status_at(RuleIndex::new(0).checked()?, 4000),
                        Status::Unavailable
                    );
                    raster.check(&config, &model.snapshot(), 4000, "LATCH ACK SNOOZE", true, true)?;
                    model.tick(5100);
                    check!(pager.select(&config, &model.snapshot(), 1, 5100, true).is_some());
                    raster.check(&config, &model.snapshot(), 5100, "LATCHED / ACK", true, true)?;
                    // A fresh activation retires prior acknowledgment; stale is never fresh Active.
                    sample(&mut model, 3., 5200)?;
                    raster.check(&config, &model.snapshot(), 5200, "LATCHED / ACK", false, true)?;
                    sample(&mut model, 3., 5300)?;
                    raster.check(&config, &model.snapshot(), 5300, "LATCHED", false, false)?;
                    sample(&mut model, 0., 5400)?;
                    sample(&mut model, 0., 5500)?;
                    raster.check(&config, &model.snapshot(), 5500, "CLEARED ACK DUE", false, true)?;
                    check_eq!(
                        acknowledge(&config, &mut model, 5500, &mut requests)?.page(),
                        Page::Dashboard
                    );
                    raster.check(&config, &model.snapshot(), 5500, "", false, true)?;
                    // The other ordering: acknowledgment while active, expiry, qualified clear.
                    sample(&mut model, 3., 5600)?;
                    sample(&mut model, 3., 5700)?;
                    check_eq!(
                        acknowledge(&config, &mut model, 5700, &mut requests)?.page(),
                        Page::Dashboard
                    );
                    for now in (5800..=10700).step_by(100) {
                        sample(&mut model, 3., now)?;
                    }
                    raster.check(&config, &model.snapshot(), 10700, "ACTIVE / ACK", false, false)?;
                    sample(&mut model, 0., 10800)?;
                    sample(&mut model, 0., 10900)?;
                    raster.check(&config, &model.snapshot(), 10900, "", false, true)?;
                }
            }
        }
        Ok(())
    }

    /// Ordinary unacknowledged warnings blink while fresh and lose visible eligibility when stale.
    ///
    /// # Errors
    /// Returns an error for a lost blink phase or missing availability marker.
    #[test]
    fn ordinary_unacknowledged_warning_keeps_blink_and_unavailability() -> Result<(), String> {
        let config = fixture(GaugeKind::ALL[0], Span::OneByOne, false)?;
        let mut model = AcquisitionModel::demo_configured(&config);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let mut raster = RasterCheck::new();
        raster.check(&config, &model.snapshot(), 100, "", false, false)?;
        model.tick(1000);
        check!(
            !model
                .snapshot()
                .warning_eligibility(RuleIndex::new(0).checked()?, 1000)
                .visible()
        );
        raster.check(&config, &model.snapshot(), 1000, "", false, true)?;
        Ok(())
    }

    /// Compare `marker` and optional `stale` quality glyphs against `full`.
    /// Use the independent badge layout for `config` with `snapshot` at `now` ms.
    ///
    /// # Errors
    /// Returns invalid geometry, out-of-bounds badge rows or pixel mismatches.
    fn badge(
        config: &ValidatedConfig,
        snapshot: &DashboardSnapshot,
        now: u64,
        marker: &str,
        stale: bool,
        full: &AlignedFrame,
    ) -> Result<(), String> {
        let geometry = config.config().orientation.geometry();
        let portrait = geometry == Geometry::Portrait;
        let line_height = if portrait { 7_u32 } else { 8 };
        let baseline = if portrait { 5_i32 } else { 6_i32 };
        // Independent complete badge glyph oracle in its dedicated lane.
        // FONT4X6 uses4px advance; every complete label fits the interior.
        let rect = config
            .config()
            .widgets
            .first()
            .checked()?
            .placement
            .rect_in(geometry)
            .checked()?;
        let width = usize::from(rect.width);
        let inner = width.checked_sub(4).checked()?;
        check!(marker.len().checked_mul(4).checked()? <= inner);
        let mut expected = AlignedFrame::boxed();
        let mut target = St7789Renderer::with_geometry(&mut expected.0, geometry);
        let palette = config.config().widgets.first().checked()?.colors.warning;
        let background: Rgb565 = RawU16::new(palette.background.0).into();
        let foreground = RawU16::new(palette.foreground.0).into();
        let y = i32::from(rect.y).checked_add(if portrait { 9 } else { 15 }).checked()?;
        let center = i32::from(rect.x)
            .checked_add(i32::from(rect.width >> 1_u8))
            .checked()?
            .checked_sub(i32::from(portrait))
            .checked()?;
        let origin = |text: &str| -> Result<i32, String> {
            let advance = text.len().checked_mul(4).checked()?.checked_sub(1).checked()?;
            center.checked_sub(i32::try_from(advance >> 1_u8).checked()?).checked()
        };
        let x = origin(marker)?;
        let glyph_y = y.checked_add(baseline).checked()?;
        let rows = if stale {
            line_height.checked_mul(2).checked()?
        } else {
            line_height
        };
        target
            .fill_solid(
                &Rectangle::new(
                    Point::new(i32::from(rect.x).checked_add(2).checked()?, y),
                    Size::new(u32::try_from(inner).checked()?, rows),
                ),
                background,
            )
            .checked()?;
        check_eq!(
            Text::new(
                marker,
                Point::new(x, glyph_y),
                MonoTextStyle::new(&FONT_4X6, foreground),
            )
            .draw(&mut target)
            .map(|cursor| cursor.y),
            Ok(glyph_y)
        );
        if stale {
            let status_y = glyph_y.checked_add(i32::try_from(line_height).checked()?).checked()?;
            let unavailable = if snapshot.quality(SensorId::Boost, now) == Quality::Stale {
                "DATA STALE"
            } else {
                "UNAVAILABLE"
            };
            check_eq!(
                Text::new(
                    unavailable,
                    Point::new(origin(unavailable)?, status_y,),
                    MonoTextStyle::new(&FONT_4X6, foreground),
                )
                .draw(&mut target)
                .map(|cursor| cursor.y),
                Ok(status_y)
            );
        }
        let top = usize::try_from(y).checked()?;
        for row in top..top.checked_add(usize::try_from(rows).checked()?).checked()? {
            let start = row
                .checked_mul(usize::from(geometry.width()))
                .checked()?
                .checked_add(usize::from(rect.x))
                .checked()?
                .checked_add(2)
                .checked()?
                .checked_mul(2)
                .checked()?;
            let end = start.checked_add(inner.checked_mul(2).checked()?).checked()?;
            check_eq!(
                full.0.get(start..end).checked()?,
                expected.0.get(start..end).checked()?,
                "incomplete badge {marker}, {stale}, {:?}/{:?}, row{row}",
                config.config().widgets.first().checked()?.gauge.kind,
                config.config().widgets.first().checked()?.placement.span
            );
        }

        Ok(())
    }
}
