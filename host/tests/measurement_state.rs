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
//! Coherent raw sensor ingestion, mode-specific peak indication and statistics reset.

#[cfg(test)]
mod tests {
    //! Compare the displayed measurement with raw history across reset and rejection.

    use dashboard_host_validation::sensor_state::{PeakMode, SensorState};

    /// Valid new timestamps publish current/extrema together; duplicate, backward and invalid samples leave state
    /// unchanged.
    ///
    /// # Panics
    /// Fails if an accepted sample fails to update current and historical state.
    #[test]
    fn accepted_measurement_updates_current_history_and_extrema_together() {
        let mut state = SensorState::new();
        assert!(state.ingest(-20.0, 100, PeakMode::Maximum));
        assert_eq!(
            (state.value(), state.minimum(), state.maximum()),
            (Some(-20.0), Some(-20.0), Some(-20.0))
        );
        assert!(!state.is_new_peak());
        for (value, time) in [(50.0, 100), (60.0, 99), (f32::NAN, 101), (1_000_001.0, 102)] {
            assert!(!state.ingest(value, time, PeakMode::Maximum));
            assert_eq!(
                (state.value(), state.minimum(), state.maximum()),
                (Some(-20.0), Some(-20.0), Some(-20.0))
            );
            assert!(!state.is_new_peak());
        }
        assert!(state.ingest(-19.0, 103, PeakMode::Maximum));
        assert!(state.is_new_peak());
        assert_eq!(state.maximum(), Some(-19.0));
    }

    /// A decreasing voltage extends the raw range in every mode, but only Range mode signals its new lower peak.
    ///
    /// # Panics
    /// Fails if a peak mode reports the wrong extremum or excursion.
    #[test]
    fn peak_modes_distinguish_upper_extremum_range_and_disabled_highlight() {
        for (mode, should_flash) in [
            (PeakMode::Maximum, false),
            (PeakMode::Range, true),
            (PeakMode::None, false),
        ] {
            let mut state = SensorState::new();
            assert!(state.ingest(12.6, 0, mode));
            assert!(!state.is_new_peak());
            assert!(state.ingest(12.2, 1, mode));
            assert_eq!(state.is_new_peak(), should_flash);
            assert_eq!((state.minimum(), state.maximum()), (Some(12.2), Some(12.6)));
        }
    }

    /// Reset preserves current value while clearing history/trend; the last accepted timestamp cannot refill statistics
    /// twice.
    ///
    /// # Panics
    /// Fails if reset loses current data or admits a rejected sample.
    #[test]
    fn statistic_reset_preserves_current_and_rejects_duplicate_repopulation() {
        let mut state = SensorState::new();
        for at in (0_u16..=6_000).step_by(200) {
            assert!(state.ingest(f32::from(at) / 1_000.0 - 20.0, u64::from(at), PeakMode::Maximum));
        }
        assert_eq!(state.get_trend(), Some(true));
        state.reset_statistics();
        assert_eq!(
            (state.value(), state.minimum(), state.maximum()),
            (Some(-14.0), Some(-14.0), Some(-14.0))
        );
        assert_eq!(state.get_average(), None);
        assert_eq!(state.history().count(), 0);
        assert_eq!(state.get_trend(), None);
        assert!(!state.is_new_peak());
        assert!(!state.ingest(-10.0, 6_000, PeakMode::Maximum));
        assert!(state.ingest(-14.0, 6_001, PeakMode::Maximum));
        assert_eq!(state.get_average(), Some(-14.0));
        assert!(!state.is_new_peak());
    }
}
