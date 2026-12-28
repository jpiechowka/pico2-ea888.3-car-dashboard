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
//! Configured per-widget rules retain independent channel qualification, dwell and hysteresis.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Drive independently configured warning lanes through time and quality changes.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::alarms::{RuleAlerts, RuleEngine, RuleIndex, Status};
    use dashboard_host_validation::samples::{Quality, SensorId};
    use dashboard_host_validation::view_config::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns rule index `n` within 0..64.
    ///
    /// # Errors
    /// Reports an out-of-range rule position.
    fn index(n: usize) -> Result<RuleIndex, String> { RuleIndex::new(n).checked() }

    /// Returns eight full views with 64 boost rules, including disabled duplicates and a distinct final threshold.
    /// Activation/clear dwell is 500/250 ms.
    ///
    /// # Errors
    /// Reports a view or rule that exceeds its slot or fails validation.
    fn maximum() -> Result<ValidatedConfig, String> {
        let mut config = default_config();
        config.views.clear();
        config.widgets.clear();
        for view in 1..=8 {
            config
                .views
                .push(View {
                    id: view,
                    name: "View".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for cell in 0_u8..8 {
                let mut widget = default_widget(
                    Channel::Boost,
                    u16::from(view)
                        .strict_sub(1)
                        .strict_mul(8)
                        .strict_add(u16::from(cell))
                        .strict_add(1),
                    view,
                    Placement {
                        column: cell.strict_rem(4),
                        row: cell.strict_div(4),
                        span: Span::OneByOne,
                    },
                );
                widget.warning.enabled = cell != 1;
                widget.warning.trigger = if view == 8 && cell == 7 { 1.0 } else { 3.0 };
                widget.warning.clear = widget.warning.trigger - 0.2;
                widget.warning.on_ms = 500;
                widget.warning.off_ms = 250;
                config.widgets.push(widget).checked()?;
            }
        }
        validate(config).checked()
    }

    /// Ingests boost `boost` in bar with fixed companion values into `model` at `at` ms; panics on rejection.
    ///
    /// # Panics
    /// Fails if the model rejects a fixture batch at the supplied time.
    fn sample(
        model: &mut AcquisitionModel<&ValidatedConfig>,
        boost: f32,
        at: u64,
    ) {
        assert!(model.ingest_batch([boost, 90., 95., 80., 30., 700., 13.8, 1.], at));
    }

    /// Rule 63 remains independent of channel zero and disabled duplicates within fixed rule-storage bounds.
    ///
    /// # Errors
    /// Returns an error on cross-talk between rule 63, channel zero and disabled duplicates.
    #[test]
    fn rule63_is_independent_from_channel0_and_disabled_duplicate() -> Result<(), String> {
        let config = maximum()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        for at in [0, 250, 500] {
            sample(&mut model, 2., at);
        }
        let snapshot = model.snapshot();
        check_eq!(snapshot.rule_status_at(index(63)?, 500), Status::Active);
        check_eq!(snapshot.rule_status_at(index(0)?, 500), Status::Normal);
        check_eq!(snapshot.rule_status_at(index(1)?, 500), Status::Disabled);
        check_eq!(snapshot.rule_status_at(index(63)?, 1000), Status::Active);
        check_eq!(snapshot.rule_status_at(index(63)?, 1001), Status::Unavailable);
        check_eq!(snapshot.rule_status_at(index(63)?, 499), Status::Unavailable);
        check!(RuleIndex::new(64).is_none());
        check!(RuleIndex::new(usize::MAX).is_none());
        check!(size_of::<RuleEngine<'_>>() <= 4376);
        check!(size_of::<RuleAlerts>() <= 680);
        Ok(())
    }

    /// Faults and stale gaps restart dwell; statistics reset preserves an already qualified active warning.
    ///
    /// # Errors
    /// Returns an error on reuse of alarm dwell across a fault, sample gap or reset.
    #[test]
    fn faults_gaps_and_statistics_resets_do_not_reuse_dwell() -> Result<(), String> {
        let config = maximum()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        sample(&mut model, 2., 0);
        sample(&mut model, 2., 250);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 500), Status::Pending);
        check!(model.mark_fault(SensorId::Boost, Quality::TransportError, 300));
        check_eq!(model.snapshot().rule_status_at(index(63)?, 300), Status::Unavailable);
        for (at, status) in [(500, Status::Pending), (750, Status::Pending), (1000, Status::Active)] {
            sample(&mut model, 2., at);
            check_eq!(model.snapshot().rule_status_at(index(63)?, at), status);
        }
        check!(model.reset_statistics(1));
        check_eq!(model.snapshot().rule_status_at(index(63)?, 1000), Status::Active);
        sample(&mut model, 2., 1501);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 1501), Status::Pending);
        for at in [1751, 2001] {
            sample(&mut model, 2., at);
        }
        check_eq!(model.snapshot().rule_status_at(index(63)?, 2001), Status::Active);
        sample(&mut model, 0.8, 2251);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 2251), Status::Active);
        sample(&mut model, 0.8, 2501);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 2501), Status::Normal);
        Ok(())
    }

    /// Vehicle applicability cannot qualify absent sources or missing context needed by a voltage warning.
    ///
    /// # Errors
    /// Returns an error on activation of a rule without vehicle applicability evidence.
    #[test]
    fn vehicle_applicability_does_not_enable_unknown_sources_or_contexts() -> Result<(), String> {
        use dashboard_host_validation::samples::{Quantity, Sample, Source};
        let mut document = default_config();
        document.widgets.first_mut().checked()?.warning.enabled = true;
        document.widgets.first_mut().checked()?.warning.applicability = Applicability::VehicleAndDemo;
        let config = validate(document).checked()?;
        let initial = AcquisitionModel::configured(&config, 0x7E8);
        check_eq!(initial.snapshot().rule_status_at(index(0)?, 0), Status::Unavailable);
        check_eq!(initial.snapshot().rule_status_at(index(1)?, 0), Status::Disabled);
        let mut voltage_document = config.config().clone();
        let voltage = voltage_document
            .widgets
            .iter()
            .position(|w| w.channel == Channel::Battery.into())
            .checked()?;
        voltage_document
            .widgets
            .get_mut(voltage)
            .checked()?
            .warning
            .applicability = Applicability::VehicleAndDemo;
        voltage_document.widgets.get_mut(voltage).checked()?.warning.on_ms = 1;
        let voltage_config = validate(voltage_document).checked()?;
        let mut model = AcquisitionModel::configured(&voltage_config, 0x7E8);
        for at in [1, 250] {
            model
                .ingest_sample(
                    Sample {
                        value: Quantity::ModuleVolts(10.),
                        source: Source::Obd { ecu: 0x7E8, pid: 0x42 },
                        sequence: at,
                        received_at_ms: at,
                    },
                    at,
                )
                .checked()?;
        }
        check_eq!(
            model.snapshot().rule_status_at(index(voltage)?, 250),
            Status::Unavailable
        );
        Ok(())
    }

    /// All 64 rules use their configured channel, so a lambda fault invalidates only lambda rules.
    ///
    /// # Errors
    /// Returns an error on context metadata from a channel other than the rule source.
    #[test]
    fn every_rule_uses_its_channel_for_context_metadata_expiry_and_faults() -> Result<(), String> {
        let mut rules = maximum()?.config().clone();
        for (i, widget) in rules.widgets.iter_mut().enumerate() {
            let channel = *Channel::ALL.get(i.strict_add(3).strict_rem(8)).checked()?;
            let mut replacement = default_widget(channel, widget.id, widget.view, widget.placement);
            replacement.warning.enabled = true;
            *widget = replacement;
        }
        let cfg = validate(rules).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        for at in [0, 250, 500, 750, 1000] {
            check!(model.ingest_batch([10., 150., 120., 130., 80., 1100., 10., 0.7], at));
        }
        for i in 0..64 {
            check_eq!(
                model.snapshot().rule_status_at(index(i)?, 1000),
                Status::Active,
                "rule {i}"
            );
        }
        check!(model.mark_fault(SensorId::Lambda, Quality::InvalidPayload, 1100));
        for (i, widget) in cfg.config().widgets.iter().enumerate() {
            check_eq!(
                model.snapshot().rule_status_at(index(i)?, 1100),
                if widget.channel == Channel::Lambda.into() {
                    Status::Unavailable
                } else {
                    Status::Active
                },
                "rule {i}"
            );
        }
        Ok(())
    }

    /// Time-only expiry changes neither sample sequence nor sensors and prevents later backdated dwell reuse.
    ///
    /// # Errors
    /// Returns an error on an expired dwell that survives a timer-only update.
    #[test]
    fn time_only_ticks_invalidate_expired_dwell_without_sampling_or_rebinding() -> Result<(), String> {
        let config = maximum()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        sample(&mut model, 2., 0);
        sample(&mut model, 2., 250);
        let pending = model.snapshot();
        model.tick(500);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 500), Status::Pending);
        check_eq!(model.snapshot().sequence(), pending.sequence());
        check_eq!(model.snapshot().sensors(), pending.sensors());
        model.tick(1_000_000);
        check_eq!(
            model.snapshot().rule_status_at(index(63)?, 1_000_000),
            Status::Unavailable
        );
        // The rule clock remembers the time-only gap even if a later caller offers
        // a reading captured after the last sample but before the last tick.
        sample(&mut model, 2., 500);
        check_eq!(model.snapshot().rule_status_at(index(63)?, 500), Status::Unavailable);
        for (at, status) in [
            (1_000_001, Status::Pending),
            (1_000_251, Status::Pending),
            (1_000_501, Status::Active),
        ] {
            sample(&mut model, 2., at);
            check_eq!(model.snapshot().rule_status_at(index(63)?, at), status);
        }
        Ok(())
    }

    /// Inclusive window thresholds require measurement-driven activation/clear dwell; ticks cannot qualify them.
    ///
    /// # Errors
    /// Returns an error on an incorrect v4 endpoint comparison or use of the wrong unit.
    #[test]
    fn v4_windows_use_inclusive_endpoints_and_measurement_dwell() -> Result<(), String> {
        for mode in [LimitMode::InsideWindow, LimitMode::OutsideWindow] {
            let mut source = default_config();
            source.widgets.truncate(1);
            let w = &mut source.widgets.first_mut().checked()?.warning;
            w.enabled = true;
            w.mode = mode;
            w.on_ms = 100;
            w.off_ms = 100;
            (w.trigger, w.clear, w.advanced.trigger_high, w.advanced.clear_high) = if mode == LimitMode::OutsideWindow {
                (0.0, 1.0, 3.0, 2.0)
            } else {
                (1.0, 0.0, 2.0, 3.0)
            };
            let trigger = w.trigger;
            let clear = w.clear;
            let validated = validate(source).checked()?;
            let mut model = AcquisitionModel::demo_configured(&validated);
            sample(&mut model, trigger, 0);
            check_eq!(model.snapshot().rule_status_at(index(0)?, 0), Status::Pending);
            for at in 1..100 {
                model.tick(at);
            }
            check_eq!(model.snapshot().rule_status_at(index(0)?, 99), Status::Pending);
            sample(&mut model, trigger, 100);
            check_eq!(model.snapshot().rule_status_at(index(0)?, 100), Status::Active);
            sample(&mut model, clear, 200);
            check_eq!(model.snapshot().rule_status_at(index(0)?, 200), Status::Active);
            sample(&mut model, clear, 300);
            check_eq!(model.snapshot().rule_status_at(index(0)?, 300), Status::Normal);
        }
        Ok(())
    }

    /// Both ends of inside/outside windows are inclusive, with adjacent hysteresis preserving prior state.
    ///
    /// # Errors
    /// Returns an error on an incorrect high endpoint or hysteresis transition between adjacent windows.
    #[test]
    fn v4_window_high_endpoints_and_adjacent_hysteresis_are_inclusive() -> Result<(), String> {
        for mode in [LimitMode::InsideWindow, LimitMode::OutsideWindow] {
            for high in [false, true] {
                let mut source = default_config();
                source.widgets.truncate(1);
                let w = &mut source.widgets.first_mut().checked()?.warning;
                w.enabled = true;
                w.mode = mode;
                w.on_ms = 100;
                w.off_ms = 100;
                (w.trigger, w.clear, w.advanced.trigger_high, w.advanced.clear_high) =
                    if mode == LimitMode::OutsideWindow {
                        (0., 1., 3., 2.)
                    } else {
                        (1., 0., 2., 3.)
                    };
                let (trigger, clear, adjacent) = match (mode, high) {
                    (LimitMode::OutsideWindow, false) => (0., 1., 0.5),
                    (LimitMode::OutsideWindow, true) => (3., 2., 2.5),
                    (LimitMode::InsideWindow, false) => (1., 0., 0.5),
                    _ => (2., 3., 2.5),
                };
                let validated = validate(source).checked()?;
                let mut acquisition = AcquisitionModel::demo_configured(&validated);
                sample(&mut acquisition, adjacent, 0);
                sample(&mut acquisition, adjacent, 100);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 100), Status::Normal);
                sample(&mut acquisition, trigger, 200);
                acquisition.tick(300);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 300), Status::Pending);
                sample(&mut acquisition, trigger, 300);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 300), Status::Active);
                sample(&mut acquisition, adjacent, 400);
                sample(&mut acquisition, adjacent, 500);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 500), Status::Active);
                sample(&mut acquisition, clear, 600);
                acquisition.tick(700);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 700), Status::Active);
                sample(&mut acquisition, clear, 700);
                check_eq!(acquisition.snapshot().rule_status_at(index(0)?, 700), Status::Normal);
            }
        }
        Ok(())
    }
}
