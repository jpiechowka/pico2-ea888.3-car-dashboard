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
//! Canonical-to-display conversions and immutable prepared filters, with numeric and retained-pixel oracles.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Canonical-to-display conversions and immutable prepared filters, with numeric and retained-pixel oracles.
    use core::array;
    use std::io::{Write as _, stderr};

    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::configured_scene::widget_text;
    use dashboard_host_validation::presentation::format_value;
    use dashboard_host_validation::samples::SensorId;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::widgets::cell_text::CellText;
    use dashboard_host_validation::widgets::value_text::fit_value;
    use embedded_graphics::geometry::Size;

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Fixed kPa/bar units ignore the physical pressure toggle; absolute Fahrenheit applies its affine offset.
    ///
    /// # Errors
    /// Returns an error for an incorrect temperature offset or pressure toggle response.
    #[test]
    fn configured_readout_uses_affine_temperature_and_fixed_pressure_units() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.readout = Readout::Kpa;
        raw.widgets.first_mut().checked()?.advanced.secondary = Secondary::Bar;
        raw.widgets.first_mut().checked()?.display.decimals = 3;
        raw.widgets.get_mut(3).checked()?.advanced.readout = Readout::Fahrenheit;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        check!(model.ingest_batch([1., 100., 100., 100., 100., 100., 12., 1.], 0));
        let snapshot = model.snapshot();
        let text = |index, toggle| {
            Ok::<_, String>(
                widget_text(
                    config.config().widgets.get(index).checked()?,
                    &snapshot,
                    0,
                    toggle,
                    config.stoich(),
                    &config.config().fuel,
                )
                .0,
            )
        };
        check_eq!(text(0, false)?[0], "100.000");
        check_eq!(text(0, true)?[0], "100.000");
        check_eq!(text(0, true)?[1], "1.000 BAR");
        // Every temperature input above is canonical 100 C.
        check_eq!(text(3, false)?[0], "212F");
        Ok(())
    }

    use dashboard_host_validation::presentation::{PresentationState, Unit, smoothing_alpha};

    /// A same-batch view round trip retains its sticky change effect so the prepared filter resets despite ending on
    /// the original view.
    ///
    /// # Errors
    /// Returns an error for a filter retained across an accepted view round trip.
    #[test]
    fn accepted_same_batch_view_round_trip_resets_the_prepared_filter() -> Result<(), String> {
        use dashboard_core::control_session::ControlSession;
        use dashboard_core::controls::ControlBatch;
        use dashboard_core::input_model::EncoderBatch;
        use dashboard_core::input_trace::Observation;
        use dashboard_core::logging::LogStore;
        use dashboard_core::render::FpsMode;
        use embassy_sync::blocking_mutex::raw::NoopRawMutex;
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        raw.controls.screens[0].encoder_click = ControlAction::NextView;
        raw.views
            .push(View {
                id: 2,
                name: "Other".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        let mut widget = raw.widgets.first().checked()?.clone();
        widget.id = 100;
        widget.view = 2;
        raw.widgets.push(widget).checked()?;
        let cfg = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(0.), 1000));
        check!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 1000, false)
                .widget(0)
                .is_some()
        );
        check!(model.ingest_batch(values(1.), 1100));
        let snapshot = model.snapshot();
        let smooth = state
            .prepare(&cfg, &snapshot, 1, 1100, false)
            .widget(0)
            .checked()?
            .value
            .checked()?;
        check!(smooth > 0. && smooth < 0.1);
        let mut session = ControlSession::new(&cfg, FpsMode::Off, false);
        let effect = session.apply(
            &cfg,
            &cfg.config().controls,
            ControlBatch::default(),
            EncoderBatch {
                presses: 2,
                button: Some(Observation {
                    observed_us: 1_101_000,
                    accepted_us: 1_101_000,
                    events: 2,
                }),
                ..Default::default()
            },
            &LogStore::<NoopRawMutex>::new(),
            1101,
        );
        check_eq!(effect.ignored, 0);
        check!(effect.navigation.view);
        check_eq!(effect.observations.checked()?.events, 2);
        check_eq!(session.view_id(), 1);
        // Firmware consumes this sticky effect before preparing the frozen frame.
        if effect.navigation.view {
            state.reset();
        }
        let actual = state
            .prepare(&cfg, &snapshot, session.view_id(), 1101, false)
            .widget(0)
            .checked()?
            .value;
        let expected = PresentationState::new()
            .prepare(&cfg, &snapshot, 1, 1101, false)
            .widget(0)
            .checked()?
            .value;
        check_eq!(actual, expected);
        check_eq!(actual, Some(1.));
        Ok(())
    }

    /// Conversion bases distinguish absolute/difference temperatures and keep bounded text or explicit unavailable
    /// markers at extremes.
    ///
    /// # Errors
    /// Returns an error for a conversion that admits an invalid basis or display value.
    #[test]
    fn conversion_basis_and_display_domain_are_bounded_and_fail_closed() -> Result<(), String> {
        check_eq!(Unit::Fahrenheit.value(0., 14.7).to_bits(), 32.0_f32.to_bits());
        check_eq!(Unit::Fahrenheit.value(100., 14.7).to_bits(), 212.0_f32.to_bits());
        check_eq!(Unit::Fahrenheit.difference(10., 14.7).to_bits(), 18.0_f32.to_bits());
        check_eq!(Unit::Kpa.value(1., 14.7).to_bits(), 100.0_f32.to_bits());
        check!((f64::from(Unit::Psi.value(1., 14.7)) - 14.503_773_773_020_923).abs() < 0.000_001_f64);
        check!((f64::from(Unit::Psi.value(-0.5, 14.7)) + 7.251_886_886_510_461).abs() < 0.000_001_f64);
        check_eq!(Unit::Afr.value(0.8, 15.).to_bits(), 12.0_f32.to_bits());
        for (unit, min, max) in [
            (Unit::Fahrenheit, -100., 2000.),
            (Unit::Kpa, -1., 10.),
            (Unit::Psi, -1., 10.),
            (Unit::Volts, 0., 65.535),
            (Unit::Afr, 0.01, 10.),
        ] {
            for canonical in [min, -0., 0., 0.00049, 0.00051, max] {
                for stoich in [5., 25.] {
                    for decimals in [0, 3] {
                        let mut line = heapless::String::new();
                        format_value(&mut line, canonical, unit, stoich, decimals, "MAX ", unit.suffix());
                        check!(!line.is_empty() && line.len() <= 16);
                        check!(line == "--" || line.ends_with(unit.suffix()));
                    }
                }
            }
        }
        let mut line = heapless::String::try_from("old").checked()?;
        format_value(&mut line, f32::MAX, Unit::Fahrenheit, 25., 3, "MAX ", "F");
        check_eq!(line, "--");
        Ok(())
    }

    /// Samples the full 0..=16 normalized exponential domain against f64 exp, bounding absolute alpha error to 0.001.
    ///
    /// # Errors
    /// Returns an out-of-range filter coefficient, tolerance failure or diagnostic I/O error.
    #[test]
    fn dense_exponential_domain_stays_within_display_tolerance() -> Result<(), String> {
        // Accepted absolute alpha error 0.001: <=0.1% of a target step.
        let mut worst = 0.0_f64;
        for i in 0..=160_000 {
            let x = f64::from(u32::try_from(i).checked()?) / 10_000.0_f64;
            let got = smoothing_alpha(i, 10_000);
            let want = 1.0_f64 - (-x).exp();
            worst = worst.max((f64::from(got) - want).abs());
            check!((0.0..=1.0).contains(&got));
        }
        check!(worst <= 0.001_f64, "worst absolute alpha error {worst}");
        writeln!(stderr().lock(), "dense alpha max absolute error={worst}").checked()?;
        Ok(())
    }

    /// Returns validated defaults with a 1000ms boost filter; invalid fixture admission returns an error.
    ///
    /// # Errors
    /// Returns an error for a missing default widget or rejected smoothing setting.
    fn smooth_config() -> Result<ValidatedConfig, String> {
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        validate(raw).checked()
    }
    /// Returns canonical sensor-order values with `boost` in bar and fixed finite companion readings.
    fn values(boost: f32) -> [f32; 8] { [boost, 90., 80., 80., 30., 600., 12., 1.] }

    /// Duplicate preparation cannot advance filtering; clock reversal, staleness, view/owner changes and reset discard
    /// prior filter state.
    ///
    /// # Errors
    /// Returns an error for a repeated filter advance or missed state reset.
    #[test]
    fn visible_filter_advances_once_and_resets_for_time_stale_owner_view_and_statistics() -> Result<(), String> {
        let cfg = smooth_config()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(0.), 1000));
        check_eq!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 1000, false)
                .widget(0)
                .checked()?
                .value,
            Some(0.)
        );
        check!(model.ingest_batch(values(1.), 1100));
        let snapshot = model.snapshot();
        let prepared = state.prepare(&cfg, &snapshot, 1, 1100, false);
        let first = prepared.widget(0).checked()?.value.checked()?;
        check!((first - 0.095_162_58).abs() < 0.001);
        for _ in 0_i32..10_i32 {
            check_eq!(
                prepared.widget(0).checked()?.value.checked()?.to_bits(),
                first.to_bits()
            );
        }
        check_eq!(
            state
                .prepare(&cfg, &snapshot, 1, 1100, false)
                .widget(0)
                .checked()?
                .value,
            Some(first)
        );
        // The repeated sample cannot advance the producer. Reversed presentation time
        // makes that sample ineligible until the display clock catches up.
        check!(!model.ingest_batch(values(1.), 1100));
        check_eq!(model.snapshot(), snapshot);
        check_eq!(
            state
                .prepare(&cfg, &snapshot, 1, 1099, false)
                .widget(0)
                .checked()?
                .value,
            None
        );
        check_eq!(
            state
                .prepare(&cfg, &snapshot, 1, 1100, false)
                .widget(0)
                .checked()?
                .value,
            Some(1.)
        );
        check_eq!(
            state
                .prepare(&cfg, &snapshot, 1, 9999, false)
                .widget(0)
                .checked()?
                .value,
            None
        );
        check!(model.ingest_batch(values(0.5), 10000));
        check_eq!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 10000, false)
                .widget(0)
                .checked()?
                .value,
            Some(0.5)
        );
        check!(
            state
                .prepare(&cfg, &model.snapshot(), 2, 10000, false)
                .widget(0)
                .is_none()
        );
        check!(model.ingest_batch(values(1.), 10100));
        check_eq!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 10100, false)
                .widget(0)
                .checked()?
                .value,
            Some(1.)
        );
        replacement_resets_filter(&mut state, &cfg)?;
        Ok(())
    }

    /// Irregular targets follow an independent f64 elapsed-time filter while raw snapshot values retain exact input
    /// bits.
    ///
    /// # Errors
    /// Returns an error for a filtered trajectory or raw statistic outside the reference.
    #[test]
    fn irregular_changing_targets_and_raw_statistics_have_independent_trajectories() -> Result<(), String> {
        let cfg = smooth_config()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        let mut expected = 0_f64;
        let mut last = 0;
        for (now, target) in [
            (0, 0.),
            (17, 1.),
            (83, 1.),
            (170, 0.4),
            (220, 0.8),
            (500, 0.2),
            (600, 0.2),
            (20000, 1.),
        ] {
            check!(model.ingest_batch(values(target), now));
            let snapshot = model.snapshot();
            let output = state
                .prepare(&cfg, &snapshot, 1, now, false)
                .widget(0)
                .checked()?
                .value
                .checked()?;
            let elapsed = f64::from(u32::try_from(now - last).checked()?);
            let delta = (1.0_f64 - (-elapsed / 1000.).exp()) * (f64::from(target) - expected);
            expected += delta;
            check!(
                (f64::from(output) - expected).abs() <= 0.002_f64,
                "{now}: {output} vs {expected}"
            );
            check_eq!(
                snapshot.value_at(SensorId::Boost, now).checked()?.to_bits(),
                target.to_bits()
            );
            last = now;
        }
        Ok(())
    }

    /// Text, gauge and both retained buffer keys consume the same frozen filter result without repeated advancement.
    ///
    /// # Errors
    /// Returns an error for text, gauge or retained pixels from different filter epochs.
    #[test]
    fn prepared_text_gauge_and_retained_keys_share_one_filter_epoch() -> Result<(), String> {
        use dashboard_host_validation::configured_scene::Layout;
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::vehicle_status::VehicleStatus;
        use dashboard_host_validation::{AlignedFrame, colors};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        raw.widgets.first_mut().checked()?.advanced.readout = Readout::Kpa;
        raw.widgets.first_mut().checked()?.gauge.kind = GaugeKind::Horizontal;
        raw.widgets.first_mut().checked()?.display.decimals = 3;
        let cfg = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(0.), 0));
        check!(state.prepare(&cfg, &model.snapshot(), 1, 0, false).widget(0).is_some());
        check!(model.ingest_batch(values(1.), 100));
        let snapshot = model.snapshot();
        let readings = state.prepare(&cfg, &snapshot, 1, 100, false);
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Layout::new(&cfg, 1, false),
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: 100,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.,
            fps_average: 0.,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        check_eq!(scene.configured_text(0).checked()?.0[0], "9.516");
        let gauge = scene.gauge_reading(0).checked()?;
        check!((gauge.value.checked()? - 9.516).abs() < 0.001);
        check_eq!(gauge.min.to_bits(), (-100.0_f32).to_bits());
        check_eq!(gauge.max.to_bits(), 300.0_f32.to_bits());
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut full = AlignedFrame::boxed();
        scene.draw_full(&mut St7789Renderer::new(&mut full.0));
        for (index, frame) in frames.iter_mut().enumerate() {
            let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), index, &scene);
            redraw::check(redraw, &scene);
            check!(frame.0 == full.0);
            check_eq!(cache.prepare(index, &scene).cells, 0);
            check_eq!(cache.prepare(index, &scene).cells, 0);
        }
        check_eq!(scene.configured_text(0).checked()?.0[0], "9.516");
        Ok(())
    }

    /// Readout/span/gauge combinations show AFR assumptions only when AFR is visible and hide stale secondary
    /// statistics.
    ///
    /// # Errors
    /// Returns an error for an unsupported readout or missing AFR assumption.
    #[test]
    fn all_readout_modes_obey_capabilities_and_keep_afr_assumptions_visible_only_with_afr() -> Result<(), String> {
        let base = default_config();
        for kind in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                for (channel, readouts) in [
                    (
                        Channel::Boost,
                        &[Readout::FollowBoost, Readout::Bar, Readout::Psi, Readout::Kpa][..],
                    ),
                    (
                        Channel::Lambda,
                        &[Readout::Lambda, Readout::Afr, Readout::LambdaAndAfr][..],
                    ),
                    (Channel::Water, &[Readout::Celsius, Readout::Fahrenheit][..]),
                    (Channel::Battery, &[Readout::Volts][..]),
                ] {
                    let mut widget = base
                        .widgets
                        .iter()
                        .find(|w| w.channel == channel.into())
                        .checked()?
                        .clone();
                    widget.gauge.kind = kind;
                    widget.placement.span = span;
                    for &readout in readouts {
                        widget.advanced.readout = readout;
                        widget.display.afr = readout.includes_afr().into();
                        for decimals in [0, 3] {
                            widget.display.decimals = decimals;
                            for toggle in [false, true] {
                                let mut model = AcquisitionModel::demo();
                                check!(model.ingest_batch(values(1.), 0));
                                let snapshot = model.snapshot();
                                let CellText(text) = widget_text(
                                    &widget,
                                    &snapshot,
                                    0,
                                    toggle,
                                    25.,
                                    &Fuel::Stoichiometric { ratio: 25. },
                                );
                                let secondary = kind.is_numeric() || span != Span::OneByOne;
                                if readout == Readout::LambdaAndAfr {
                                    check_eq!(!text[1].is_empty(), secondary);
                                    check_eq!(!text[5].is_empty(), secondary, "hidden AFR has no assumption line");
                                }
                                if readout == Readout::Afr {
                                    check_eq!(text[5], "S 25.00");
                                }
                                if readout == Readout::Lambda {
                                    check!(text[1].is_empty() && text[5].is_empty());
                                }
                                let CellText(stale) =
                                    widget_text(&widget, &snapshot, 100_000, toggle, 25., &Fuel::EquivalentGasoline);
                                check_eq!(stale[0], "--");
                                check!(stale[1..5].iter().all(|lane| lane.is_empty()));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Fixed pressure units ignore toggles and suppress duplicate secondary units; `FollowBoost` exposes bar only
    /// beside PSI.
    ///
    /// # Errors
    /// Returns an error for a duplicated secondary or a changed fixed pressure unit.
    #[test]
    fn duplicate_secondary_is_omitted_and_fixed_pressure_ignores_toggle() -> Result<(), String> {
        let base = default_config();
        let mut widget = base.widgets.first().checked()?.clone();
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch(values(-0.5), 0));
        let snapshot = model.snapshot();
        for (primary, secondary) in [
            (Readout::Bar, Secondary::Bar),
            (Readout::Psi, Secondary::Psi),
            (Readout::Kpa, Secondary::Kpa),
        ] {
            widget.advanced.readout = primary;
            widget.advanced.secondary = secondary;
            let CellText(bar_text) = widget_text(&widget, &snapshot, 0, false, 14.7, &Fuel::EquivalentGasoline);
            let CellText(psi_text) = widget_text(&widget, &snapshot, 0, true, 14.7, &Fuel::EquivalentGasoline);
            check_eq!(bar_text, psi_text);
            check!(bar_text[1].is_empty());
        }
        widget.advanced.readout = Readout::FollowBoost;
        widget.advanced.secondary = Secondary::Bar;
        check!(widget_text(&widget, &snapshot, 0, false, 14.7, &Fuel::EquivalentGasoline).0[1].is_empty());
        check_eq!(
            widget_text(&widget, &snapshot, 0, true, 14.7, &Fuel::EquivalentGasoline).0[1],
            "-0.50 BAR"
        );
        Ok(())
    }

    /// Disabled smoothing/reduced motion expose exact raw values while warnings, extrema, averages and held peaks
    /// remain canonical.
    ///
    /// # Errors
    /// Returns an error for a display filter affecting raw warnings, extrema or peaks.
    #[test]
    fn smoothing_off_reduced_motion_and_raw_warning_extrema_peak_paths_remain_canonical() -> Result<(), String> {
        use dashboard_host_validation::alarms::RuleIndex;
        use dashboard_host_validation::samples::SensorId;
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        raw.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Maximum;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        let smooth = validate(raw.clone()).checked()?;
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 0;
        let off = validate(raw.clone()).checked()?;
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        raw.reduced_motion = true;
        let reduced = validate(raw).checked()?;
        let mut models = [&smooth, &off, &reduced].map(|setting| Box::new(AcquisitionModel::demo_configured(setting)));
        let mut states = array::from_fn::<_, 3, _>(|_| PresentationState::new());
        for (now, target) in [(0, 0.), (100, 3.), (200, 3.), (300, -0.5), (400, 0.3)] {
            for model in &mut models {
                check!(model.ingest_batch(values(target), now));
            }
            let snapshots = models.each_ref().map(|model| model.snapshot());
            for (i, ((state, snapshot), cfg)) in states
                .iter_mut()
                .zip(&snapshots)
                .zip([&smooth, &off, &reduced])
                .enumerate()
            {
                let reading = state.prepare(cfg, snapshot, 1, now, false).widget(0).checked()?;
                if i > 0 {
                    check_eq!(reading.value.checked()?.to_bits(), target.to_bits());
                }
                let channel = snapshot.sensor(SensorId::Boost);
                let original = snapshots[0].sensor(SensorId::Boost);
                check_eq!(
                    channel.minimum().map(f32::to_bits),
                    original.minimum().map(f32::to_bits)
                );
                check_eq!(
                    channel.maximum().map(f32::to_bits),
                    original.maximum().map(f32::to_bits)
                );
                check_eq!(
                    channel.get_average().map(f32::to_bits),
                    original.get_average().map(f32::to_bits)
                );
                check_eq!(
                    reading.peak.map(f32::to_bits),
                    snapshots[0]
                        .peak_at(RuleIndex::new(0).checked()?, now)
                        .map(f32::to_bits)
                );
                check_eq!(
                    reading.warning,
                    snapshots[0].warning_eligibility(RuleIndex::new(0).checked()?, now)
                );
            }
        }
        Ok(())
    }

    /// Step response stays monotonic/bounded; long stalls and extreme elapsed time snap without overflow.
    ///
    /// # Errors
    /// Returns an error for an overshoot, reversal or delayed convergence after a stall.
    #[test]
    fn step_response_is_monotonic_bounded_and_stalls_snap_without_overflow() -> Result<(), String> {
        let cfg = smooth_config()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(0.), 0));
        check!(state.prepare(&cfg, &model.snapshot(), 1, 0, false).widget(0).is_some());
        let mut last = 0.;
        for now in (1..=2000).step_by(17) {
            check!(model.ingest_batch(values(1.), now));
            let y = state
                .prepare(&cfg, &model.snapshot(), 1, now, false)
                .widget(0)
                .checked()?
                .value
                .checked()?;
            check!(y >= last && y <= 1.);
            last = y;
        }
        check!(model.ingest_batch(values(0.), 20_000));
        check_eq!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 20_000, false)
                .widget(0)
                .checked()?
                .value,
            Some(0.)
        );
        check_eq!(smoothing_alpha(u64::MAX, 50).to_bits(), 1.0_f32.to_bits());
        check_eq!(smoothing_alpha(0, 50).to_bits(), 0.0_f32.to_bits());
        check_eq!(smoothing_alpha(0, 0).to_bits(), 1.0_f32.to_bits());
        Ok(())
    }

    /// Untracked snapshot identity and source mismatch prevent adopting another owner's filtered state; valid recovery
    /// snaps.
    ///
    /// # Errors
    /// Returns an error for reuse of filtered data after source or identity loss.
    #[test]
    fn identity_exhaustion_and_source_changes_cannot_reuse_filtered_value() -> Result<(), String> {
        use dashboard_host_validation::acquisition::DashboardSnapshot;
        use dashboard_host_validation::samples::{DataMode, Source};
        let cfg = smooth_config()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(0.), 0));
        check!(state.prepare(&cfg, &model.snapshot(), 1, 0, false).widget(0).is_some());
        check!(model.ingest_batch(values(1.), 100));
        let snapshot = model.snapshot();
        check!(
            state
                .prepare(&cfg, &snapshot, 1, 100, false)
                .widget(0)
                .checked()?
                .value
                .checked()?
                < 1.
        );
        // Public untracked snapshots cannot accidentally adopt a tracked owner's state.
        let mut untracked = DashboardSnapshot::EMPTY;
        *untracked.sensors_mut() = *snapshot.sensors();
        *untracked.metadata_mut() = *snapshot.metadata();
        untracked.set_mode(DataMode::Demo);
        check_eq!(
            state
                .prepare(&cfg, &untracked, 1, 101, false)
                .widget(0)
                .checked()?
                .value,
            Some(1.)
        );
        // An unavailable/mismatched source clears immediately; valid recovery snaps.
        let mut bad = snapshot;
        bad.metadata_mut()[0].source = Source::Unknown;
        check_eq!(
            state.prepare(&cfg, &bad, 1, 102, false).widget(0).checked()?.value,
            None
        );
        check_eq!(
            state.prepare(&cfg, &snapshot, 1, 103, false).widget(0).checked()?.value,
            Some(1.)
        );
        Ok(())
    }

    /// Secondary-only rounded changes and fuel-label changes invalidate both buffers and retain full-render pixel
    /// equality.
    ///
    /// # Errors
    /// Returns an error for stale secondary units or fuel-dependent pixels.
    #[test]
    fn converted_secondary_and_fuel_only_changes_repair_both_prepared_framebuffers() -> Result<(), String> {
        use dashboard_host_validation::configured_scene::Layout;
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::vehicle_status::VehicleStatus;
        use dashboard_host_validation::{AlignedFrame, colors};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.secondary = Secondary::Psi;
        raw.widgets.first_mut().checked()?.display.decimals = 0;
        raw.widgets.first_mut().checked()?.display.extrema = false;
        raw.widgets.first_mut().checked()?.display.average = false;
        raw.widgets.get_mut(1).checked()?.display.decimals = 0;
        raw.widgets.get_mut(1).checked()?.display.graph = false;
        let cfg = validate(raw.clone()).checked()?;
        raw.fuel = Fuel::Stoichiometric { ratio: 14.7 };
        let fuel = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut presentation = PresentationState::new();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        let mut previous_primary = None;
        let mut previous_secondary = None;
        for (now, boost, lambda, config) in [(0, 1., 1., &cfg), (1, 1.08, 1.01, &cfg), (2, 1.08, 1.01, &fuel)] {
            let mut batch = values(boost);
            batch[7] = lambda;
            check!(model.ingest_batch(batch, now));
            let snapshot = model.snapshot();
            let readings = presentation.prepare(config, &snapshot, 1, now, false);
            let scene = DashboardScene {
                readings: Some(&readings),
                layout: Layout::new(config, 1, false),
                measurements: &snapshot,
                status: VehicleStatus::Demo,
                now_ms: now,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.,
                fps_average: 0.,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            let primary = scene.configured_text(0).checked()?.0[0].clone();
            let secondary = scene.configured_text(0).checked()?.0[1].clone();
            if now == 1 {
                check_eq!(Some(&primary), previous_primary.as_ref());
                check!(Some(&secondary) != previous_secondary.as_ref());
            }
            previous_primary = Some(primary);
            previous_secondary = Some(secondary);
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (index, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), index, &scene);
                check!(redraw.cells & 3 != 0);
                check!(frame.0 == reference.0);
            }
        }
        Ok(())
    }

    /// Duplicate timestamps retain signed-zero bits, and a long stall returns the target's exact representation.
    ///
    /// # Errors
    /// Returns an error for a signed-zero change or inexact target after a long stall.
    #[test]
    fn duplicate_time_preserves_signed_zero_and_long_stall_snaps_exact_target_bits() -> Result<(), String> {
        let cfg = smooth_config()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut state = PresentationState::new();
        check!(model.ingest_batch(values(-0.0), 0));
        check!(state.prepare(&cfg, &model.snapshot(), 1, 0, false).widget(0).is_some());
        check!(model.ingest_batch(values(1.), 1));
        let snapshot = model.snapshot();
        // A duplicate display timestamp uses the prior immutable frame value.
        // The old snapshot is fresh at zero and preserves its signed-zero bits.
        let mut zero_model = AcquisitionModel::demo_configured(&cfg);
        check!(zero_model.ingest_batch(values(-0.0), 0));
        let zero = zero_model.snapshot();
        check!(state.prepare(&cfg, &zero, 1, 0, false).widget(0).is_some());
        check_eq!(
            state
                .prepare(&cfg, &zero, 1, 0, false)
                .widget(0)
                .checked()?
                .value
                .checked()?
                .to_bits(),
            (-0.0_f32).to_bits()
        );
        check!(state.prepare(&cfg, &snapshot, 1, 1, false).widget(0).is_some());
        check!(model.ingest_batch(values(0.1), 20_000));
        check_eq!(
            state
                .prepare(&cfg, &model.snapshot(), 1, 20_000, false)
                .widget(0)
                .checked()?
                .value
                .checked()?
                .to_bits(),
            0.1_f32.to_bits()
        );
        Ok(())
    }

    /// Independent endpoint/negative-rounding strings fit every widget span after unit conversion.
    ///
    /// # Errors
    /// Returns an error for an incorrect transformed endpoint or signed rounded label.
    #[test]
    fn transformed_domain_endpoints_and_sign_rounding_have_explicit_text_oracles() -> Result<(), String> {
        use dashboard_host_validation::presentation::format_value;
        for (unit, x, stoich, decimals, want) in [
            (Unit::Fahrenheit, -100., 14.7, 0, "-148F"),
            (Unit::Fahrenheit, -100., 14.7, 3, "-148.000F"),
            (Unit::Fahrenheit, 2000., 14.7, 0, "3632F"),
            (Unit::Fahrenheit, 2000., 14.7, 3, "3632.000F"),
            (Unit::Kpa, -1., 14.7, 3, "-100.000 kPa"),
            (Unit::Kpa, 10., 14.7, 0, "1000 kPa"),
            (Unit::Psi, -1., 14.7, 3, "-14.504 PSI"),
            (Unit::Psi, 10., 14.7, 3, "145.038 PSI"),
            (Unit::Volts, 65.535, 14.7, 3, "65.535V"),
            (Unit::Volts, 65.535, 14.7, 0, "66V"),
            (Unit::Afr, 10., 25., 3, "250.000"),
            (Unit::Afr, 0.01, 5., 3, "0.050"),
            (Unit::Bar, -0.00049, 14.7, 3, "-0.000 BAR"),
            (Unit::Bar, -0.00051, 14.7, 3, "-0.001 BAR"),
        ] {
            let mut out = heapless::String::new();
            format_value(&mut out, x, unit, stoich, decimals, "", unit.suffix());
            check_eq!(out, want);
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                let rect = Placement {
                    column: 0,
                    row: 0,
                    span,
                }
                .rect()
                .checked()?;
                check!(fit_value(&out, Size::new(u32::from(rect.width) - 4, 22), 3).is_some());
            }
        }
        Ok(())
    }

    /// Confirm the prepared filter in `state` restarts on a new owner of `cfg` and on statistics reset.
    ///
    /// # Errors
    /// Returns sample rejection, reset refusal or an unexpected first displayed value.
    fn replacement_resets_filter(
        state: &mut PresentationState,
        cfg: &ValidatedConfig,
    ) -> Result<(), String> {
        let mut replacement = AcquisitionModel::demo_configured(cfg);
        check!(replacement.ingest_batch(values(0.), 10101));
        check_eq!(
            state
                .prepare(cfg, &replacement.snapshot(), 1, 10101, false)
                .widget(0)
                .checked()?
                .value,
            Some(0.)
        );
        check!(replacement.ingest_batch(values(1.), 10200));
        check!(replacement.reset_statistics(1));
        check_eq!(
            state
                .prepare(cfg, &replacement.snapshot(), 1, 10200, false)
                .widget(0)
                .checked()?
                .value,
            Some(1.)
        );
        Ok(())
    }
}
