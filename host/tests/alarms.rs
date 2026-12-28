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
//! Synthetic alarm qualification, hysteresis/dwell and producer-owned warning publication.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Synthetic alarm qualification, hysteresis/dwell and producer-owned warning publication.
    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::alarms::{AlarmEngine, Context, EgtLocation, Limit, Rule, Status};
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::samples::{Quality, SensorId, Source};
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::view_config::ValidatedConfig;

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Returns a demo-only rule for sensor `id` and canonical `limit`, with 500ms
    /// activation/300ms clearing dwell; fails if the fixture policy is invalid.
    ///
    /// # Errors
    /// Returns an error for an invalid sensor, threshold or dwell policy.
    fn policy(
        id: SensorId,
        limit: Limit,
    ) -> Result<Rule, String> {
        Rule::new(id, Source::Demo, limit, 500, 300, "synthetic test only").checked()
    }
    /// Returns an engine enabling only `id` with canonical `limit` and the synthetic
    /// fixture's dwell policy; fails if rule/engine validation fails.
    ///
    /// # Errors
    /// Returns an error for an invalid sensor lane or rejected rule set.
    fn engine(
        id: SensorId,
        limit: Limit,
    ) -> Result<AlarmEngine, String> {
        let mut rules = [None; 8];
        *rules.get_mut(lane(id)?).checked()? = Some(policy(id, limit)?);
        AlarmEngine::new(rules).checked()
    }
    /// Publishes `value` in `id`'s canonical unit into demo `model` at milliseconds
    /// `at`, retaining nominal other channels; fails if batch admission fails.
    ///
    /// # Errors
    /// Returns an error for a missing sensor lane or rejected demo batch.
    fn samples(
        model: &mut AcquisitionModel<&ValidatedConfig>,
        id: SensorId,
        value: f32,
        at: u64,
    ) -> Result<(), String> {
        let mut values = [1.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0];
        *values.get_mut(lane(id)?).checked()? = value;
        check!(model.ingest_batch(values, at));
        Ok(())
    }
    /// Returns context only for `id`, bound to `model`'s latest source/sequence/time,
    /// with running/warm/no-cut, 80% load, target lambda 0.8 and measured manifold EGT.
    ///
    /// Requires a timestamped sample for that sensor.
    ///
    /// # Errors
    /// Returns an error for a missing metadata lane or untimestamped sample.
    fn context(
        model: &AcquisitionModel<&ValidatedConfig>,
        id: SensorId,
    ) -> Result<[Option<Context>; 8], String> {
        let snapshot = model.snapshot();
        let meta = *snapshot.metadata().get(lane(id)?).checked()?;
        let mut contexts = [None; 8];
        *contexts.get_mut(lane(id)?).checked()? = Some(Context {
            source: meta.source,
            sequence: meta.sequence,
            received_at_ms: meta.received_at_ms.checked()?,
            running: Some(true),
            warm: Some(true),
            load_percent: Some(80.0),
            fuel_cut: Some(false),
            target_lambda: Some(0.8),
            egt_location: EgtLocation::MeasuredManifold,
        });
        Ok(contexts)
    }

    /// New qualified samples drive exact activation/clear dwell; repeatedly evaluating one sample cannot finish
    /// activation.
    ///
    /// # Errors
    /// Returns an error for a dwell change on repeated samples or a wrong hysteresis boundary.
    #[test]
    fn hysteresis_and_dwell_require_new_samples_not_repeated_render_ticks() -> Result<(), String> {
        let id = SensorId::Water;
        let mut model = AcquisitionModel::demo();
        let mut engine = engine(id, Limit::High { on: 110.0, off: 105.0 })?;
        for (at, value, active) in [
            (0, 95.0, false),
            (10, 111.0, false),
            (509, 112.0, false),
            (510, 110.0, true),
            (600, 107.0, true),
            (700, 105.0, true),
            (999, 104.0, true),
            (1000, 105.0, false),
        ] {
            samples(&mut model, id, value, at)?;
            check_eq!(engine.update(&model.snapshot(), &[None; 8], at).active(id), active);
            if at == 10 {
                check!(!engine.update(&model.snapshot(), &[None; 8], 508).active(id));
            }
        }
        Ok(())
    }

    /// Invalid threshold geometry, wrong quantity, unknown provenance, zero dwell and empty policy labels fail rule
    /// admission.
    ///
    /// # Errors
    /// Returns an error for an invalid rule that enables a threshold or claims an unknown source.
    #[test]
    fn invalid_rules_cannot_enable_thresholds_or_claim_an_unknown_source() -> Result<(), String> {
        for limit in [
            Limit::High { on: f32::NAN, off: 1.0 },
            Limit::High { on: 1.0, off: 1.0 },
            Limit::Low { on: 2.0, off: 1.0 },
            Limit::LambdaDeviation {
                on: 0.2,
                off: 0.1,
                min_load: 60.0,
            },
        ] {
            check!(Rule::new(SensorId::Water, Source::Demo, limit, 500, 300, "test").is_err());
        }
        check!(
            Rule::new(
                SensorId::Water,
                Source::Unknown,
                Limit::High { on: 110.0, off: 105.0 },
                500,
                300,
                "test"
            )
            .is_err()
        );
        check!(
            Rule::new(
                SensorId::Water,
                Source::Demo,
                Limit::High { on: 110.0, off: 105.0 },
                0,
                300,
                "test"
            )
            .is_err()
        );
        check!(
            Rule::new(
                SensorId::Water,
                Source::Demo,
                Limit::High { on: 110.0, off: 105.0 },
                500,
                300,
                ""
            )
            .is_err()
        );
        Ok(())
    }

    /// Lambda deviation requires fresh matching source/sequence plus running, warm, loaded, no-cut and target context.
    ///
    /// # Errors
    /// Returns an error for a lambda alarm without matching qualified context.
    #[test]
    fn lambda_requires_matching_fresh_running_warm_loaded_non_fuel_cut_context() -> Result<(), String> {
        let id = SensorId::Lambda;
        let mut model = AcquisitionModel::demo();
        let mut engine = engine(
            id,
            Limit::LambdaDeviation {
                on: 0.15,
                off: 0.05,
                min_load: 60.0,
            },
        )?;
        samples(&mut model, id, 0.8, 0)?; // valid enrichment matching commanded lambda
        check!(!engine.update(&model.snapshot(), &context(&model, id)?, 0).active(id));
        for at in [10, 510] {
            samples(&mut model, id, 1.1, at)?;
            check_eq!(
                engine.update(&model.snapshot(), &context(&model, id)?, at),
                engine.snapshot()
            );
        }
        check!(engine.snapshot().active(id));
        let valid = context(&model, id)?.get(lane(id)?).checked()?.checked()?;
        for invalid in [
            Context {
                fuel_cut: Some(true),
                ..valid
            },
            Context {
                running: Some(false),
                ..valid
            },
            Context {
                warm: Some(false),
                ..valid
            },
            Context {
                load_percent: Some(30.0),
                ..valid
            },
            Context {
                target_lambda: None,
                ..valid
            },
            Context { sequence: 1, ..valid },
            Context {
                source: Source::Unknown,
                ..valid
            },
            Context {
                received_at_ms: 511,
                ..valid
            },
        ] {
            let mut contexts = [None; 8];
            *contexts.get_mut(lane(id)?).checked()? = Some(invalid);
            check!(!engine.update(&model.snapshot(), &contexts, 510).active(id));
        }
        Ok(())
    }

    /// Disabled rules, freshness gaps and clock reversal suppress active output and restart sustained-condition
    /// qualification.
    ///
    /// # Errors
    /// Returns an error for an alarm active despite invalid data, timing or policy.
    #[test]
    fn disabled_unknown_stale_gap_and_clock_failure_suppress_alarms() -> Result<(), String> {
        let id = SensorId::Water;
        let mut model = AcquisitionModel::demo();
        let mut engine = engine(id, Limit::High { on: 110.0, off: 105.0 })?;
        for at in [0, 500] {
            samples(&mut model, id, 120.0, at)?;
            check_eq!(engine.update(&model.snapshot(), &[None; 8], at), engine.snapshot());
        }
        check!(engine.snapshot().active(id));
        check!(!engine.update(&model.snapshot(), &[None; 8], 3501).active(id));
        samples(&mut model, id, 120.0, 4000)?;
        check!(!engine.update(&model.snapshot(), &[None; 8], 4000).active(id));
        check!(!engine.update(&model.snapshot(), &[None; 8], 3999).active(id));
        check!(
            !AlarmEngine::new([None; 8])
                .checked()?
                .update(&model.snapshot(), &[None; 8], 4000)
                .active(id)
        );
        Ok(())
    }

    /// Rejected context consumes its sample identity, preventing later context repair from backdating activation dwell.
    ///
    /// # Errors
    /// Returns an error for an old sample used to backdate dwell after context repair.
    #[test]
    fn invalid_context_consumes_a_sample_and_cannot_backdate_dwell_on_repair() -> Result<(), String> {
        let id = SensorId::Battery;
        let mut model = AcquisitionModel::demo();
        let mut engine = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
        check_eq!(engine.snapshot().status(id), Status::Unavailable);
        samples(&mut model, id, 11.0, 0)?;
        check_eq!(
            engine.update(&model.snapshot(), &[None; 8], 0).status(id),
            Status::Unavailable
        );
        check_eq!(
            engine.update(&model.snapshot(), &context(&model, id)?, 400).status(id),
            Status::Unavailable
        );
        samples(&mut model, id, 11.0, 500)?;
        check_eq!(
            engine.update(&model.snapshot(), &context(&model, id)?, 500).status(id),
            Status::Pending
        );
        samples(&mut model, id, 11.0, 1000)?;
        check!(engine.update(&model.snapshot(), &context(&model, id)?, 1000).active(id));
        Ok(())
    }

    /// A context observation gap resets voltage dwell even while the voltage's own freshness window remains open.
    ///
    /// # Errors
    /// Returns an error for an unobserved context gap counted toward dwell.
    #[test]
    fn unobserved_context_gap_breaks_dwell_even_when_the_voltage_is_fresh() -> Result<(), String> {
        let id = SensorId::Battery;
        let mut model = AcquisitionModel::demo();
        let mut engine = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
        for at in [0, 501] {
            samples(&mut model, id, 11.0, at)?;
            check!(!engine.update(&model.snapshot(), &context(&model, id)?, at).active(id));
        }
        Ok(())
    }

    /// Each missing/invalid context field clears an active lambda alarm and cannot be repaired by replaying the same
    /// sample.
    ///
    /// # Errors
    /// Returns an error for an alarm restored without fresh data after a context failure.
    #[test]
    fn every_context_failure_clears_an_active_alarm_and_requires_new_data() -> Result<(), String> {
        let id = SensorId::Lambda;
        let limit = Limit::LambdaDeviation {
            on: 0.15,
            off: 0.05,
            min_load: 60.0,
        };
        let corruptions: &[fn(&mut Context)] = &[
            |conditions| conditions.running = Some(false),
            |conditions| conditions.running = None,
            |conditions| conditions.warm = Some(false),
            |conditions| conditions.warm = None,
            |conditions| conditions.fuel_cut = Some(true),
            |conditions| conditions.fuel_cut = None,
            |conditions| conditions.load_percent = Some(59.99),
            |conditions| conditions.load_percent = Some(100.01),
            |conditions| conditions.load_percent = Some(f32::NAN),
            |conditions| conditions.load_percent = None,
            |conditions| conditions.target_lambda = Some(0.0),
            |conditions| conditions.target_lambda = Some(2.01),
            |conditions| conditions.target_lambda = Some(f32::INFINITY),
            |conditions| conditions.target_lambda = None,
            |conditions| conditions.sequence = 1,
            |conditions| conditions.source = Source::Unknown,
            |conditions| conditions.received_at_ms = 1001,
            |conditions| conditions.received_at_ms = 749,
        ];
        for (index, corrupt) in corruptions.iter().enumerate() {
            let mut model = AcquisitionModel::demo();
            let mut alarm = engine(id, limit)?;
            for at in [500, 1000] {
                samples(&mut model, id, 1.1, at)?;
                check_eq!(
                    alarm.update(&model.snapshot(), &context(&model, id)?, at).active(id),
                    at == 1000
                );
            }
            let mut invalid = context(&model, id)?;
            corrupt(invalid.get_mut(lane(id)?).checked()?.as_mut().checked()?);
            check_eq!(
                alarm.update(&model.snapshot(), &invalid, 1000).status(id),
                Status::Unavailable,
                "case {index}"
            );
            check_eq!(
                alarm.update(&model.snapshot(), &context(&model, id)?, 1000).status(id),
                Status::Unavailable
            );
        }
        Ok(())
    }

    /// Voltage alarms require running context; EGT accepts measured manifold provenance only, excluding
    /// modeled/catalyst/unknown.
    ///
    /// # Errors
    /// Returns an error for a voltage or EGT alarm without its required provenance.
    #[test]
    fn voltage_needs_running_and_egt_needs_measured_manifold_provenance() -> Result<(), String> {
        for id in [SensorId::Battery, SensorId::Egt] {
            for variant in 0_i32..4_i32 {
                let mut model = AcquisitionModel::demo();
                let limit = if id == SensorId::Battery {
                    Limit::Low { on: 11.5, off: 12.0 }
                } else {
                    Limit::High { on: 1000.0, off: 950.0 }
                };
                let mut alarm = engine(id, limit)?;
                for at in [0, 500] {
                    samples(&mut model, id, if id == SensorId::Battery { 11.5 } else { 1000.0 }, at)?;
                    let mut ctx = context(&model, id)?;
                    let conditions = ctx.get_mut(lane(id)?).checked()?.as_mut().checked()?;
                    if id == SensorId::Battery {
                        conditions.running = match variant {
                            0_i32 => Some(true),
                            1_i32 => Some(false),
                            _ => None,
                        };
                    } else {
                        conditions.egt_location = match variant {
                            0_i32 => EgtLocation::MeasuredManifold,
                            1_i32 => EgtLocation::Modeled,
                            2_i32 => EgtLocation::Catalyst,
                            _ => EgtLocation::Unknown,
                        };
                    }
                    check_eq!(
                        alarm.update(&model.snapshot(), &ctx, at).active(id),
                        at == 500 && variant == 0_i32
                    );
                }
            }
        }
        Ok(())
    }

    /// Threshold chatter restarts dwell; metadata faults and exact context-age limits cannot preserve qualification.
    ///
    /// # Errors
    /// Returns an error for an incorrect chatter, sequence, clock or age boundary.
    #[test]
    fn chatter_clock_sequence_faults_and_context_age_have_exact_boundaries() -> Result<(), String> {
        {
            let id = SensorId::Water;
            let mut model = AcquisitionModel::demo();
            let mut alarm = engine(id, Limit::High { on: 110.0, off: 105.0 })?;
            for (at, value, active) in [
                (0, 110.0, false),
                (499, 109.9, false),
                (500, 110.0, false),
                (999, 110.0, false),
                (1000, 110.0, true),
                (1001, 105.0, true),
                (1299, 105.1, true),
                (1300, 105.0, true),
                (1599, 105.0, true),
                (1600, 105.0, false),
            ] {
                samples(&mut model, id, value, at)?;
                check_eq!(alarm.update(&model.snapshot(), &[None; 8], at).active(id), active);
            }
            let valid = model.snapshot();
            for corrupt in [0_i32, 1_i32, 2_i32, 3_i32] {
                let mut bad = valid;
                match corrupt {
                    0_i32 => bad.metadata_mut().get_mut(lane(id)?).checked()?.sequence -= 1,
                    1_i32 => bad.metadata_mut().get_mut(lane(id)?).checked()?.received_at_ms = Some(1599),
                    2_i32 => bad.metadata_mut().get_mut(lane(id)?).checked()?.source = Source::Unknown,
                    _ => bad.metadata_mut().get_mut(lane(id)?).checked()?.quality = Quality::TransportError,
                }
                check_eq!(alarm.update(&bad, &[None; 8], 1600).status(id), Status::Unavailable);
            }
        }
        let id = SensorId::Battery;
        let mut model = AcquisitionModel::demo();
        let mut alarm = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
        samples(&mut model, id, 11.0, 500)?;
        let mut ctx = context(&model, id)?;
        ctx.get_mut(lane(id)?).checked()?.as_mut().checked()?.received_at_ms = 250;
        check_eq!(alarm.update(&model.snapshot(), &ctx, 750).status(id), Status::Pending);
        check_eq!(
            alarm.update(&model.snapshot(), &ctx, 751).status(id),
            Status::Unavailable
        );
        Ok(())
    }

    /// Allowed sample/context skew cannot fill an unobserved interval or start dwell before both observations exist.
    ///
    /// # Errors
    /// Returns an error for skewed observations counted toward continuous dwell.
    #[test]
    fn context_skew_cannot_bridge_a_gap_or_backdate_sustained_condition() -> Result<(), String> {
        let id = SensorId::Battery;
        {
            let mut model = AcquisitionModel::demo();
            let mut alarm = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
            for (at, context_at) in [(500, 250), (1000, 1000)] {
                samples(&mut model, id, 11.0, at)?;
                let mut ctx = context(&model, id)?;
                ctx.get_mut(lane(id)?).checked()?.as_mut().checked()?.received_at_ms = context_at;
                check!(!alarm.update(&model.snapshot(), &ctx, at).active(id));
            }
        }
        {
            let mut model = AcquisitionModel::demo();
            let mut alarm = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
            for (at, context_at, now) in [(0, 250, 250), (500, 500, 500)] {
                samples(&mut model, id, 11.0, at)?;
                let mut ctx = context(&model, id)?;
                ctx.get_mut(lane(id)?).checked()?.as_mut().checked()?.received_at_ms = context_at;
                check!(!alarm.update(&model.snapshot(), &ctx, now).active(id));
            }
        }
        {
            let mut model = AcquisitionModel::demo();
            let mut alarm = engine(id, Limit::Low { on: 11.5, off: 12.0 })?;
            for (at, context_at) in [(0, 0), (400, 650)] {
                samples(&mut model, id, 11.0, at)?;
                let mut ctx = context(&model, id)?;
                ctx.get_mut(lane(id)?).checked()?.as_mut().checked()?.received_at_ms = context_at;
                check!(!alarm.update(&model.snapshot(), &ctx, context_at).active(id));
            }
        }
        Ok(())
    }

    /// A sample seen during clock reversal is consumed, requiring new data before recovery can start dwell again.
    ///
    /// # Errors
    /// Returns an error for a rejected observation reused after clock recovery.
    #[test]
    fn clock_fault_consumes_rejected_data_before_recovery() -> Result<(), String> {
        let id = SensorId::Water;
        let mut model = AcquisitionModel::demo();
        let mut alarm = engine(id, Limit::High { on: 110.0, off: 105.0 })?;
        samples(&mut model, id, 120.0, 1000)?;
        check_eq!(alarm.update(&model.snapshot(), &[None; 8], 1000), alarm.snapshot());
        check_eq!(alarm.update(&model.snapshot(), &[None; 8], 1500), alarm.snapshot());
        samples(&mut model, id, 120.0, 1100)?;
        check_eq!(
            alarm.update(&model.snapshot(), &[None; 8], 1499).status(id),
            Status::Unavailable
        );
        check_eq!(
            alarm.update(&model.snapshot(), &[None; 8], 1500).status(id),
            Status::Unavailable
        );
        samples(&mut model, id, 120.0, 1600)?;
        check_eq!(
            alarm.update(&model.snapshot(), &[None; 8], 1600).status(id),
            Status::Pending
        );
        Ok(())
    }

    /// Acquisition evaluates intervening normal/fault samples before watch coalescing, so unseen interruptions still
    /// reset dwell.
    ///
    /// # Errors
    /// Returns an error for an alarm transition lost before coalesced publication.
    #[test]
    fn acquisition_evaluates_normal_samples_and_faults_before_watch_coalescing() -> Result<(), String> {
        use dashboard_host_validation::samples::Quality;
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::watch::Watch;
        let id = SensorId::Water;
        let mut model = AcquisitionModel::demo();
        let watch: Watch<CriticalSectionRawMutex, _, 1> = Watch::new();
        let mut rx = watch.receiver().checked()?;
        for (at, value) in [(0, 120.0), (500, 95.0), (1000, 120.0)] {
            samples(&mut model, id, value, at)?;
            watch.sender().send(model.snapshot());
        }
        let latest = rx.try_changed().checked()?;
        check_eq!(latest.alerts_at(1000).status(id), Status::Pending);
        check!(model.mark_fault(id, Quality::TransportError, 1500));
        samples(&mut model, id, 120.0, 2000)?;
        check_eq!(model.snapshot().alerts_at(2000).status(id), Status::Pending);
        samples(&mut model, id, 120.0, 3000)?;
        check!(model.snapshot().alerts_at(3000).active(id));
        let published = model.snapshot();
        check!(!published.alerts_at(6001).active(id));
        check!(!published.alerts_at(2999).active(id));
        check_eq!(
            AcquisitionModel::new().snapshot().alerts_at(0).status(id),
            Status::Disabled
        );
        Ok(())
    }

    /// Independent priority/pixel oracles verify feedback precedence and full restoration of both buffers after warning
    /// clear.
    ///
    /// # Errors
    /// Returns an error for incorrect feedback priority or residual warning pixels.
    #[test]
    fn user_feedback_precedes_warning_and_clear_restores_both_retained_buffers() -> Result<(), String> {
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::{AlignedFrame, colors};
        let mut model = AcquisitionModel::demo();
        for at in [0, 500, 1000] {
            check!(model.ingest_batch([1.0, 140.0, 120.0, 130.0, 70.0, 1100.0, 11.0, 1.3], at));
        }
        let active = model.snapshot();
        let alerts = active.alerts_at(1000);
        check_eq!(alerts.priority(), Some(SensorId::Water));
        for popup in [
            None,
            Some(Overlay::Reset),
            Some(Overlay::Fps(FpsMode::Combined)),
            Some(Overlay::BoostUnit(true)),
            Some(Overlay::Brightness(Brightness::Percent(0))),
        ] {
            check_eq!(
                Overlay::prioritize(popup, alerts, true),
                popup.or(Some(Overlay::Critical(SensorId::Water, true)))
            );
        }
        let mut scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &active,
            now_ms: 1000,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::RED; 8],
            overlay: Some(Overlay::Brightness(Brightness::Percent(0))),
        };
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut full = AlignedFrame::boxed();
        for (popup, blink) in [
            (None, true),
            (Some(Overlay::Fps(FpsMode::Average)), false),
            (Some(Overlay::Reset), true),
            (Some(Overlay::BoostUnit(true)), false),
            (Some(Overlay::Brightness(Brightness::Percent(0))), true),
            (None, false),
            (None, true),
        ] {
            scene.overlay = popup;
            scene.blink_on = blink;
            for (i, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene);
                redraw::check(redraw, &scene);
                scene.draw_full(&mut St7789Renderer::new(&mut full.0));
                check!(frame.0 == full.0);
                // Independent overlay oracle: shared full/retained rendering must
                // not agree on the same wrong priority decision.
                let expected = popup.unwrap_or(Overlay::Critical(SensorId::Water, blink));
                expected.draw(&mut St7789Renderer::new(&mut full.0));
                check!(frame.0 == full.0, "feedback/warning priority on buffer {i}");
            }
        }
        for at in [1100, 1500, 1600] {
            check!(model.ingest_batch([1.0, 95.0, 95.0, 90.0, 30.0, 700.0, 14.0, 1.0], at));
        }
        let normal = model.snapshot();
        check_eq!(normal.alerts_at(1600).priority(), None);
        scene.measurements = &normal;
        scene.now_ms = 1600;
        for (i, frame) in frames.iter_mut().enumerate() {
            check!(cache.draw(&mut St7789Renderer::new(&mut frame.0), i, &scene).clear);
            scene.draw_full(&mut St7789Renderer::new(&mut full.0));
            check!(frame.0 == full.0, "critical overlay must fully restore buffer {i}");
        }
        Ok(())
    }

    /// Activation and clearing follow producer samples identically across 20/40/60Hz and irregular display schedules.
    ///
    /// # Errors
    /// Returns an error for an alarm transition that varies with display cadence.
    #[test]
    fn producer_alarm_timing_is_independent_of_twenty_forty_sixty_and_irregular_display_rates() -> Result<(), String> {
        for schedule in [vec![50], vec![25], vec![16, 17, 17], vec![3, 199, 7, 51, 317]] {
            let mut model = AcquisitionModel::demo();
            let mut pending = DashboardSnapshot::EMPTY;
            let mut displayed = pending;
            let mut next_display = 0;
            let mut intervals = schedule.into_iter().cycle();
            for now in 0_u64..=2500 {
                if now.is_multiple_of(100) {
                    samples(&mut model, SensorId::Water, if now < 1300 { 120.0 } else { 95.0 }, now)?;
                    pending = model.snapshot();
                    check_eq!(
                        pending.alerts_at(now).active(SensorId::Water),
                        (1000..1800).contains(&now)
                    );
                }
                if now >= next_display {
                    let has_new_sample = displayed.sequence() != pending.sequence();
                    check_eq!(displayed.accept(pending), has_new_sample);
                    check_eq!(displayed.sequence(), pending.sequence());
                    check_eq!(
                        displayed.alerts_at(now).active(SensorId::Water),
                        (1000..1800).contains(&(now.checked_div(100).checked()? * 100))
                    );
                    next_display = now + intervals.next().checked()?;
                }
            }
        }
        Ok(())
    }

    /// Return the canonical channel index for `id`.
    ///
    /// # Errors
    /// Returns an error if the published sensor order omits the requested sensor.
    fn lane(id: SensorId) -> Result<usize, String> {
        SensorId::ALL.into_iter().position(|sensor| sensor == id).checked()
    }
}
