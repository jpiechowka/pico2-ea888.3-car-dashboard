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
//! Scalar snapshot storage preserves admitted values while recovering bounded publication space.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the snapshot bits or its size budget against the recorded scenarios.
    use std::io::{Write as _, stderr};

    use dashboard_core::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_core::sensor_state::{PeakMode, SensorSnapshot, SensorState};
    use dashboard_host_validation::view_config::ValidatedConfig;

    use super::checks::{Checked as _, check, check_eq};

    /// Guards the recovered 128 bytes needed by the four-cylinder publication without raising the existing cap.
    ///
    /// # Errors
    /// Returns a failed size measurement write or exceeded snapshot or owner byte ceiling.
    #[test]
    fn scalar_snapshot_recovers_group_publication_space() -> Result<(), String> {
        writeln!(
            stderr().lock(),
            "SensorSnapshot={} DashboardSnapshot={} AcquisitionModel={}",
            size_of::<SensorSnapshot>(),
            size_of::<DashboardSnapshot>(),
            size_of::<AcquisitionModel<&ValidatedConfig>>()
        )
        .checked()?;
        check!(size_of::<SensorSnapshot>() <= 328);
        check!(size_of::<DashboardSnapshot>() <= 4160);
        check!(size_of::<AcquisitionModel<&ValidatedConfig>>() <= 0x4000);
        Ok(())
    }

    /// Public snapshots retain exact admitted float bits and retain unavailable statistics after reset.
    ///
    /// # Errors
    /// Returns a lost finite bit pattern or a statistic available after reset.
    #[test]
    fn scalar_snapshot_preserves_finite_bits_and_reset_absence() -> Result<(), String> {
        for value in [
            0.0,
            -0.0,
            f32::from_bits(1),
            -f32::from_bits(1),
            -1_000_000.0,
            1_000_000.0,
        ] {
            let mut state = SensorState::new();
            check_eq!(state.snapshot(), SensorSnapshot::EMPTY);
            check!(state.ingest(value, 0, PeakMode::None));
            let snapshot = state.snapshot();
            check_eq!(snapshot.value().checked()?.to_bits(), value.to_bits());
            check_eq!(snapshot.minimum().checked()?.to_bits(), value.to_bits());
            check_eq!(snapshot.maximum().checked()?.to_bits(), value.to_bits());
            check_eq!(
                snapshot.get_average().checked()?.to_bits(),
                state.get_average().checked()?.to_bits()
            );
            state.reset_statistics();
            check_eq!(state.snapshot().value().checked()?.to_bits(), value.to_bits());
            check_eq!(state.snapshot().get_average(), None);
        }
        Ok(())
    }

    /// Semantic equality treats opposite signed zeros as equal while getters keep their distinct bits.
    ///
    /// # Errors
    /// Returns different numeric snapshots or lost signed-zero bit distinctions.
    #[test]
    fn scalar_snapshot_signed_zero_equality_is_numeric() -> Result<(), String> {
        let mut positive = SensorState::new();
        let mut negative = SensorState::new();
        check!(positive.ingest(0.0, 0, PeakMode::None));
        check!(negative.ingest(-0.0, 0, PeakMode::None));
        check_eq!(positive.snapshot(), negative.snapshot());
        check!(
            positive.snapshot().value().checked()?.to_bits() != negative.snapshot().value().checked()?.to_bits(),
            "signed zero bits must remain distinct"
        );
        Ok(())
    }

    /// Browser replay merges only extrema, leaving reading/time/history/mean and empty source snapshots intact.
    ///
    /// # Errors
    /// Returns incorrect merged bounds or a change to value, timing, mean or history.
    #[test]
    fn scalar_snapshot_replay_merge_preserves_non_extrema_fields() -> Result<(), String> {
        let mut old = SensorState::new();
        check!(old.ingest(-1_000_000.0, 0, PeakMode::Range));
        check!(old.ingest(1_000_000.0, 5_000, PeakMode::Range));
        let mut current = SensorState::new();
        check!(current.ingest(-f32::from_bits(1), 10_000, PeakMode::Range));
        let original = current.snapshot();
        let mut merged = original;
        merged.retain_extrema_from(&old.snapshot());
        check_eq!(merged.minimum(), Some(-1_000_000.0));
        check_eq!(merged.maximum(), Some(1_000_000.0));
        check_eq!(
            merged.value().checked()?.to_bits(),
            original.value().checked()?.to_bits()
        );
        check_eq!(merged.sampled_at_ms(), original.sampled_at_ms());
        check_eq!(
            merged.get_average().checked()?.to_bits(),
            original.get_average().checked()?.to_bits()
        );
        check_eq!(
            merged.history().iter().collect::<Vec<_>>(),
            original.history().iter().collect::<Vec<_>>()
        );
        check_eq!(merged.graph_cache_identity(), original.graph_cache_identity());
        let before_empty_merge = merged;
        merged.retain_extrema_from(&SensorSnapshot::EMPTY);
        check_eq!(merged, before_empty_merge);
        let mut empty = SensorSnapshot::EMPTY;
        empty.retain_extrema_from(&old.snapshot());
        check_eq!(empty.value(), None);
        check_eq!(empty.get_average(), None);
        check_eq!(empty.minimum(), Some(-1_000_000.0));
        check_eq!(empty.maximum(), Some(1_000_000.0));
        Ok(())
    }

    /// Mean ring wrap and reset preserve every public state result through snapshot conversion, including nonfinite
    /// rejection.
    ///
    /// # Panics
    /// Fails if conversion differs from the owner after eviction or rejected samples.
    #[test]
    fn scalar_snapshot_matches_owner_across_mean_eviction_and_invalid_samples() {
        let mut state = SensorState::new();
        for index in 0..240_u64 {
            let value = match index & 3 {
                0 => -1_000_000.0,
                1 => 1_000_000.0,
                2 => f32::from_bits(1),
                _ => -0.0,
            };
            assert!(state.ingest(value, index * 5_000, PeakMode::Range));
            let snapshot = state.snapshot();
            for (actual, expected) in [
                (snapshot.value(), state.value()),
                (snapshot.minimum(), state.minimum()),
                (snapshot.maximum(), state.maximum()),
                (snapshot.get_average(), state.get_average()),
            ] {
                assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
            }
            for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1_000_001.0, -1_000_001.0] {
                assert!(!state.ingest(invalid, index * 5_000 + 1, PeakMode::Range));
                assert_eq!(state.snapshot(), snapshot);
            }
            if index == 120 {
                state.reset_statistics();
                assert_eq!(state.snapshot().get_average(), None);
            }
        }
    }
}
