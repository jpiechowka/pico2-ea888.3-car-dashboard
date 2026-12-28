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
//! Typed sample provenance, replay rejection, quality expiry and raw-statistics preservation.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check source identity, expiry and continuity across demo and vehicle modes.
    use core::panic::AssertUnwindSafe;
    use std::panic::catch_unwind;

    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot, SensorId};
    use dashboard_host_validation::samples::{DataMode, Quality, Quantity, Sample, SampleError, Source};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns an unchecked coolant sample from OBD 0x7E8/PID05 with Celsius `value`, `sequence` and receipt `at` ms.
    fn coolant(
        value: f32,
        sequence: u64,
        at: u64,
    ) -> Sample {
        Sample {
            value: Quantity::CoolantC(value),
            sequence,
            received_at_ms: at,
            source: Source::Obd { ecu: 0x7E8, pid: 0x05 },
        }
    }

    /// Vehicle startup and absent channels remain unknown, while typed admission cannot be replaced by demo injection.
    ///
    /// # Panics
    /// Fails if startup or a missing vehicle channel fabricates data.
    #[test]
    fn vehicle_startup_and_channel_absence_never_publish_zero_as_a_measurement() {
        let mut model = AcquisitionModel::new();
        assert_eq!(model.snapshot().mode(), DataMode::Vehicle);
        for sensor in SensorId::ALL {
            assert_eq!(model.snapshot().quality(sensor, 0), Quality::Unknown);
            assert_eq!(model.snapshot().value_at(sensor, 0), None);
        }
        assert!(
            !model.ingest_batch([90.0; 8], 0),
            "untyped demo injection must be disabled in Vehicle"
        );
        assert_eq!(model.ingest_sample(coolant(90.0, 1, 10), 10), Ok(()));
        let snapshot = model.snapshot();
        assert_eq!(snapshot.value_at(SensorId::Water, 10), Some(90.0));
        assert_eq!(snapshot.value_at(SensorId::Oil, 10), None);
        assert_eq!(
            snapshot
                .metadata()
                .get(SensorId::Water.channel().index())
                .map(|slot| slot.sequence),
            Some(1)
        );
    }

    /// Freshness is inclusive at its deadline; stale/backdated presentation never mutates raw history.
    ///
    /// # Errors
    /// Returns an error on a stale reading presented as current or an altered acquisition record.
    #[test]
    fn staleness_is_a_presentation_deadline_and_does_not_fabricate_history() -> Result<(), String> {
        let mut model = AcquisitionModel::new();
        model.ingest_sample(coolant(-20.0, 1, 100), 100).checked()?;
        let snapshot = model.snapshot();
        let boundary = 100 + SensorId::Water.stale_after_ms();
        check_eq!(snapshot.quality(SensorId::Water, boundary), Quality::Valid);
        check_eq!(snapshot.quality(SensorId::Water, boundary + 1), Quality::Stale);
        check_eq!(snapshot.value_at(SensorId::Water, boundary + 1), None);
        check_eq!(snapshot.quality(SensorId::Water, 99), Quality::InvalidPayload);
        check_eq!(model.snapshot(), snapshot);
        Ok(())
    }

    /// Replayed sequence/time, future receipts and mismatched PID/ECU reject without changing accepted state.
    ///
    /// # Errors
    /// Returns an error on admission of a replay, reversed timestamp or wrong source.
    #[test]
    fn sequence_time_and_source_checks_reject_replay_without_mutating_a_channel() -> Result<(), String> {
        let mut model = AcquisitionModel::new();
        model.ingest_sample(coolant(80.0, 5, 100), 100).checked()?;
        let before = model.snapshot();
        for sample in [
            coolant(100.0, 5, 101),
            coolant(100.0, 4, 102),
            coolant(100.0, 6, 100),
            coolant(100.0, 6, 99),
        ] {
            check_eq!(model.ingest_sample(sample, 200), Err(SampleError::OutOfOrder));
            check_eq!(model.snapshot(), before);
        }
        check_eq!(
            model.ingest_sample(coolant(100.0, 6, 201), 200),
            Err(SampleError::Future)
        );
        let mismatched = Sample {
            source: Source::Obd { ecu: 0x7E8, pid: 0x42 },
            ..coolant(90.0, 6, 101)
        };
        check_eq!(model.ingest_sample(mismatched, 101), Err(SampleError::Source));
        let changed_ecu = Sample {
            source: Source::Obd { ecu: 0x7E9, pid: 0x05 },
            ..coolant(90.0, 6, 101)
        };
        check_eq!(model.ingest_sample(changed_ecu, 101), Err(SampleError::Source));
        check_eq!(model.snapshot(), before);
        Ok(())
    }

    /// Faults suppress values and preserve raw statistics; only a newer valid sample restores availability.
    ///
    /// # Errors
    /// Returns an error on an invalid reading replacing retained qualified statistics.
    #[test]
    fn faults_suppress_values_preserve_statistics_and_recover_only_with_a_new_valid_sample() -> Result<(), String> {
        let mut model = AcquisitionModel::new();
        model.ingest_sample(coolant(80.0, 1, 10), 10).checked()?;
        model.ingest_sample(coolant(120.0, 2, 20), 20).checked()?;
        let before = *model.snapshot().sensor(SensorId::Water);
        check_eq!(
            model.ingest_sample(coolant(f32::NAN, 3, 30), 30),
            Err(SampleError::InvalidValue)
        );
        check_eq!(model.snapshot().quality(SensorId::Water, 30), Quality::InvalidPayload);
        check_eq!(model.snapshot().value_at(SensorId::Water, 30), None);
        let snapshot = model.snapshot();
        let after = snapshot.sensor(SensorId::Water);
        check_eq!(
            (
                after.value(),
                after.minimum(),
                after.maximum(),
                after.get_average(),
                after.sampled_at_ms()
            ),
            (
                before.value(),
                before.minimum(),
                before.maximum(),
                before.get_average(),
                before.sampled_at_ms()
            )
        );
        check_eq!(after.history().bounds(), None);
        check!(!model.mark_fault(SensorId::Water, Quality::Valid, 31));
        check!(!model.mark_fault(SensorId::Water, Quality::TransportError, 29));
        check!(model.mark_fault(SensorId::Water, Quality::TransportError, 40));
        check_eq!(
            model.ingest_sample(coolant(90.0, 4, 39), 50),
            Err(SampleError::OutOfOrder)
        );
        model.ingest_sample(coolant(90.0, 4, 50), 50).checked()?;
        check_eq!(model.snapshot().value_at(SensorId::Water, 50), Some(90.0));
        check_eq!(model.snapshot().sensor(SensorId::Water).maximum(), Some(120.0));
        check!(model.mark_fault(SensorId::Egt, Quality::Unsupported, 50));
        check_eq!(model.snapshot().quality(SensorId::Egt, 1_000_000), Quality::Unsupported);
        Ok(())
    }

    /// Demo and vehicle samples cannot cross provenance modes; empty snapshots default to unavailable vehicle data.
    ///
    /// # Errors
    /// Returns an error on a synthetic measurement admitted to the vehicle path.
    #[test]
    fn demo_is_explicit_and_cannot_cross_into_vehicle_or_masquerade_as_an_obd_source() -> Result<(), String> {
        let demo_sample = Sample {
            value: Quantity::Lambda(1.0),
            sequence: 1,
            received_at_ms: 0,
            source: Source::Demo,
        };
        let mut vehicle = AcquisitionModel::new();
        check_eq!(vehicle.ingest_sample(demo_sample, 0), Err(SampleError::Source));
        let mut demo = AcquisitionModel::demo();
        demo.ingest_sample(demo_sample, 0).checked()?;
        check_eq!(demo.snapshot().mode(), DataMode::Demo);
        check_eq!(demo.snapshot().value_at(SensorId::Lambda, 0), Some(1.0));
        check_eq!(demo.ingest_sample(coolant(80.0, 1, 10), 10), Err(SampleError::Source));
        check_eq!(DashboardSnapshot::EMPTY.mode(), DataMode::Vehicle);
        Ok(())
    }

    /// Demo batches increment each channel's own sequence and preflight exhaustion before any channel mutation.
    ///
    /// # Errors
    /// Returns an error on a missing channel sequence or mismatched demo payload.
    #[test]
    fn demo_batches_preserve_each_typed_channel_sequence_and_preflight_exhaustion() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        model
            .ingest_sample(
                Sample {
                    value: Quantity::Lambda(1.0),
                    received_at_ms: 0,
                    sequence: 100,
                    source: Source::Demo,
                },
                0,
            )
            .checked()?;
        check!(model.ingest_batch([1.0; 8], 1));
        check_eq!(
            model
                .snapshot()
                .metadata()
                .get(SensorId::Lambda.channel().index())
                .checked()?
                .sequence,
            101
        );
        check_eq!(
            model.ingest_sample(
                Sample {
                    value: Quantity::Lambda(1.0),
                    received_at_ms: 2,
                    sequence: 3,
                    source: Source::Demo,
                },
                2
            ),
            Err(SampleError::OutOfOrder)
        );

        model
            .ingest_sample(
                Sample {
                    value: Quantity::Lambda(1.0),
                    received_at_ms: 2,
                    sequence: u64::MAX,
                    source: Source::Demo,
                },
                2,
            )
            .checked()?;
        let before = model.snapshot();
        let result = catch_unwind(AssertUnwindSafe(|| model.ingest_batch([2.0; 8], 3)));
        check!(result.is_err());
        check_eq!(
            model.snapshot(),
            before,
            "exhaustion must fail before any channel changes"
        );
        Ok(())
    }

    /// Every channel expires at its bounded deadline; unrelated/out-of-range CAN response identities reject.
    ///
    /// # Panics
    /// Fails if a channel lacks a deadline or an unqualified value becomes usable.
    #[test]
    fn every_channel_has_a_bounded_deadline_and_unrelated_can_ids_are_rejected() {
        let mut demo = AcquisitionModel::demo();
        assert!(demo.ingest_batch([1.0; 8], 100));
        for sensor in SensorId::ALL {
            let limit = 100 + sensor.stale_after_ms();
            assert_eq!(demo.snapshot().quality(sensor, limit), Quality::Valid);
            assert_eq!(demo.snapshot().quality(sensor, limit + 1), Quality::Stale);
            assert_eq!(demo.snapshot().value_at(sensor, u64::MAX), None);
        }
        for ecu in [0, 0x123, 0x7E0, 0x7E7, 0x7F0, 0x800, u16::MAX] {
            let mut vehicle = AcquisitionModel::new();
            assert_eq!(
                vehicle.ingest_sample(
                    Sample {
                        source: Source::Obd { ecu, pid: 5 },
                        ..coolant(0.0, 1, 0)
                    },
                    0
                ),
                Err(SampleError::Source)
            );
        }
    }

    /// Replayed measurements cannot refresh peak hold, and invalid payloads clear the configured peak immediately.
    ///
    /// # Errors
    /// Returns an error on a replayed peak or incorrect reset of raw extrema.
    #[test]
    fn configured_raw_peaks_reject_replays_and_clear_on_invalid_payload() -> Result<(), String> {
        use dashboard_host_validation::alarms::RuleIndex;
        use dashboard_host_validation::view_config::*;
        let mut document = default_config();
        let position = document
            .widgets
            .iter()
            .position(|w| w.channel == Channel::Water.into())
            .checked()?;
        document.widgets.get_mut(position).checked()?.advanced.peak_mode = PeakSelection::Maximum;
        document.widgets.get_mut(position).checked()?.advanced.peak_hold_ms = 200;
        let config = validate(document).checked()?;
        let mut acquisition = AcquisitionModel::configured(&config, 0x7E8);
        let index = RuleIndex::new(position).checked()?;
        acquisition.ingest_sample(coolant(120., 1, 100), 100).checked()?;
        check_eq!(acquisition.snapshot().peak_at(index, 100), Some(120.));
        check_eq!(
            acquisition.ingest_sample(coolant(130., 1, 200), 200),
            Err(SampleError::OutOfOrder)
        );
        acquisition.tick(300);
        check_eq!(acquisition.snapshot().peak_at(index, 300), None);
        acquisition.ingest_sample(coolant(110., 2, 310), 310).checked()?;
        check_eq!(
            acquisition.ingest_sample(coolant(f32::NAN, 3, 320), 320),
            Err(SampleError::InvalidValue)
        );
        check_eq!(acquisition.snapshot().peak_at(index, 320), None);
        Ok(())
    }
}
