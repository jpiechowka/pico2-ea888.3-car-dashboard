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
//! Per-widget raw peak selection/expiry remains independent of paint cadence and smoothing.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the rule, raw peak or expiry time against the recorded scenarios.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::alarms::RuleIndex;
    use dashboard_host_validation::samples::{Quality, SensorId};
    use dashboard_host_validation::view_config::*;

    use super::checks::{Checked as _, check, check_eq};
    /// Returns three boost widgets: maximum for 200/400ms and minimum for 200ms,
    /// with warnings disabled so peak markers are tested independently.
    ///
    /// # Errors
    /// Reports invalid peak thresholds or placement.
    fn config() -> Result<ValidatedConfig, String> {
        let mut settings = default_config();
        settings.widgets.truncate(3);
        for (i, w) in settings.widgets.iter_mut().enumerate() {
            *w = default_widget(Channel::Boost, w.id, w.view, w.placement);
            w.display = default_widget(Channel::Boost, 1, 1, w.placement).display;
            w.advanced = AdvancedDisplay::for_channel(Channel::Boost, false);
            w.warning.enabled = false;
            w.advanced.peak_mode = if i == 2 {
                PeakSelection::Minimum
            } else {
                PeakSelection::Maximum
            };
            w.advanced.peak_hold_ms = if i == 1 { 400 } else { 200 };
        }
        validate(settings).checked()
    }
    /// Publishes canonical boost `x` bar into demo model `acquisition` at milliseconds `at`;
    /// panics if the fixture violates monotonic valid batch admission.
    ///
    /// # Panics
    /// Fails if the configured acquisition rejects the timestamped boost batch.
    fn sample(
        acquisition: &mut AcquisitionModel<&ValidatedConfig>,
        x: f32,
        at: u64,
    ) {
        assert!(acquisition.ingest_batch([x, 90., 95., 80., 30., 700., 13.8, 1.], at));
    }
    /// Returns widget-rule `i`'s currently eligible peak from `acquisition` at milliseconds
    /// `now`, or `None` for expired/unqualified state; returns an error for an invalid rule index.
    ///
    /// # Errors
    /// Reports a rule index outside the widget bank.
    fn peak(
        acquisition: &AcquisitionModel<&ValidatedConfig>,
        i: usize,
        now: u64,
    ) -> Result<Option<f32>, String> {
        Ok(acquisition.snapshot().peak_at(RuleIndex::new(i).checked()?, now))
    }
    /// Coalesced raw extrema preserve each widget's duration/selection, expire via publication and clear on transport
    /// failure.
    ///
    /// # Errors
    /// Returns incorrect raw extrema, rule-specific expiry, publication or fault clearing.
    #[test]
    fn raw_extremes_survive_coalescing_with_independent_durations() -> Result<(), String> {
        let settings = config()?;
        let mut acquisition = AcquisitionModel::demo_configured(&settings);
        sample(&mut acquisition, 1., 0);
        sample(&mut acquisition, 3., 20);
        sample(&mut acquisition, -0.5, 40);
        sample(&mut acquisition, 2., 60);
        check_eq!(peak(&acquisition, 0, 60)?, Some(3.));
        check_eq!(peak(&acquisition, 1, 60)?, Some(3.));
        check_eq!(peak(&acquisition, 2, 60)?, Some(-0.5));
        let before = acquisition.snapshot();
        acquisition.tick(220);
        let after = acquisition.snapshot();
        check_eq!(peak(&acquisition, 0, 220)?, None);
        check_eq!(peak(&acquisition, 1, 220)?, Some(3.));
        check_eq!(peak(&acquisition, 2, 220)?, Some(-0.5));
        check_eq!(before.sequence(), after.sequence());
        check!(
            before.publication_identity() != after.publication_identity(),
            "coalesced peaks must republish"
        );
        acquisition.tick(240);
        check_eq!(peak(&acquisition, 2, 240)?, None);
        sample(&mut acquisition, 2., 250);
        check_eq!(peak(&acquisition, 0, 250)?, Some(2.));
        check_eq!(peak(&acquisition, 1, 250)?, Some(3.));
        check!(acquisition.mark_fault(SensorId::Boost, Quality::TransportError, 260));
        check_eq!(peak(&acquisition, 0, 260)?, None);
        Ok(())
    }
    /// Duplicate samples, reset, stale time and clock reversal cannot retain or extend expired peak markers.
    ///
    /// # Errors
    /// Returns a repeated, invalid or regressed sample that extended the peak deadline.
    #[test]
    fn repeats_invalids_staleness_and_reset_cannot_extend_markers() -> Result<(), String> {
        let settings = config()?;
        let mut acquisition = AcquisitionModel::demo_configured(&settings);
        sample(&mut acquisition, 3., 0);
        check!(!acquisition.ingest_batch([3., 90., 95., 80., 30., 700., 13.8, 1.], 0));
        acquisition.tick(200);
        check_eq!(peak(&acquisition, 0, 200)?, None);
        sample(&mut acquisition, 2., 210);
        check!(acquisition.reset_statistics(1));
        check_eq!(peak(&acquisition, 0, 210)?, None);
        sample(&mut acquisition, 1., 220);
        acquisition.tick(1000);
        check_eq!(peak(&acquisition, 1, 1000)?, None);
        sample(&mut acquisition, 2., 1100);
        acquisition.tick(1000);
        check_eq!(peak(&acquisition, 0, 1100)?, None);
        Ok(())
    }

    /// An accepted but already stale delayed sample contributes no valid peak-mask bit.
    ///
    /// # Errors
    /// Returns an unexpected valid peak from the delayed stale observation.
    #[test]
    fn delayed_stale_sample_never_publishes_a_valid_peak_marker() -> Result<(), String> {
        use dashboard_host_validation::samples::{Quantity, Sample, Source};
        let settings = config()?;
        let mut acquisition = AcquisitionModel::demo_configured(&settings);
        acquisition
            .ingest_sample(
                Sample {
                    value: Quantity::BoostBar(3.),
                    source: Source::Demo,
                    sequence: 1,
                    received_at_ms: 100,
                },
                1000,
            )
            .checked()?;
        check_eq!(acquisition.snapshot().peaks().valid_mask(), 0);
        Ok(())
    }
}
