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
//! Offline cylinder admission, independent freshness and coherent publication regressions.

#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Verify per-cylinder sample admission, expiry, generation identity and synthetic output.
    use core::panic::AssertUnwindSafe;
    use core::time::Duration;
    use std::panic::catch_unwind;
    use std::thread;
    use std::time::Instant;

    use dashboard_core::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_core::ignition::{Cylinder, IgnitionSample, IgnitionSnapshot, IgnitionSource};
    use dashboard_core::samples::{DataMode, Quality, SampleError, Source};

    use super::support::{Checked as _, check, check_eq};

    /// Returns a synthetic candidate for `cylinder` with signed `degrees`, millisecond
    /// receive `at` and explicit per-cylinder `sequence`; the owner still validates it.
    const fn sample(
        cylinder: Cylinder,
        degrees: f32,
        at: u64,
        sequence: u64,
    ) -> IgnitionSample {
        IgnitionSample {
            cylinder,
            degrees,
            received_at_ms: at,
            sequence,
            source: Source::Demo,
        }
    }

    /// Returns success when vehicle ignition stays unsupported and new demo cylinders have no readings.
    ///
    /// # Errors
    ///
    /// Reports unexpected vehicle admission, publication changes or a fabricated demo value.
    #[test]
    fn vehicle_stays_unsupported_and_new_demo_stays_unknown() -> Result<(), String> {
        let mut vehicle = AcquisitionModel::new();
        let before = vehicle.snapshot();
        check!(!vehicle.ingest_ignition_demo([0.0; 4], 0));
        check_eq!(
            vehicle.ingest_ignition(sample(Cylinder::One, 0.0, 0, 1), 0),
            Err(SampleError::Source)
        );
        check_eq!(vehicle.snapshot(), before);
        let demo = AcquisitionModel::demo().snapshot();
        for cylinder in Cylinder::ALL {
            check_eq!(before.ignition().quality_at(cylinder, 0), Quality::Unsupported);
            check_eq!(demo.ignition().quality_at(cylinder, 0), Quality::Unknown);
            check_eq!(demo.ignition().value_at(cylinder, DataMode::Demo, 0), None);
            check_eq!(demo.ignition().received_at_ms(cylinder), None);
            check_eq!(demo.ignition().source(cylinder), IgnitionSource::Unknown);
        }

        Ok(())
    }

    /// Returns success when each cylinder expires after 500 ms and statistics reset preserves sample age.
    ///
    /// # Errors
    ///
    /// Reports a sample rejection, changed sign bit, expiry error or unintended refresh.
    #[test]
    fn cylinders_expire_independently_and_reset_does_not_refresh() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        for (cylinder, at, degrees) in [
            (Cylinder::One, 0, 0.0),
            (Cylinder::Two, 1, -2.5),
            (Cylinder::Three, 2, 1.25),
            (Cylinder::Four, 3, -0.0),
        ] {
            owner.ingest_ignition(sample(cylinder, degrees, at, 1), at).checked()?;
        }
        let before = owner.snapshot();
        check_eq!(before.sequence(), 4);
        for (i, cylinder) in Cylinder::ALL.into_iter().enumerate() {
            let at = u64::try_from(i).checked()?;
            check_eq!(
                before.ignition().quality_at(cylinder, at.checked_add(500).checked()?),
                Quality::Valid
            );
            check_eq!(
                before.ignition().quality_at(cylinder, at.checked_add(501).checked()?),
                Quality::Stale
            );
            check_eq!(
                before
                    .ignition()
                    .value_at(cylinder, DataMode::Demo, at.checked_add(501).checked()?),
                None
            );
            check_eq!(before.ignition().value_at(cylinder, DataMode::Vehicle, at), None);
        }
        check_eq!(
            before
                .ignition()
                .value_at(Cylinder::Four, DataMode::Demo, 3)
                .checked()?
                .to_bits(),
            (-0.0_f32).to_bits()
        );
        check!(owner.reset_statistics(1));
        check_eq!(owner.snapshot().ignition(), before.ignition());
        owner
            .ingest_ignition(sample(Cylinder::Four, -7.0, 502, 2), 502)
            .checked()?;
        let after = owner.snapshot();
        check_eq!(after.ignition().quality_at(Cylinder::Two, 502), Quality::Stale);
        check_eq!(
            after.ignition().value_at(Cylinder::Four, DataMode::Demo, 502),
            Some(-7.0)
        );
        check_eq!(
            before.ignition().value_at(Cylinder::Four, DataMode::Demo, 3),
            Some(-0.0)
        );

        Ok(())
    }

    /// Returns success when typed invalid values fault one cylinder while batches skip only invalid members.
    ///
    /// # Errors
    ///
    /// Reports a bound, quality, status, sequence or sibling publication mismatch.
    #[test]
    fn numeric_bounds_typed_faults_and_batch_ignore_are_distinct() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        check!(owner.ingest_ignition_demo([-327.68, 327.67, 0.0, -0.0], 0));
        for (cylinder, expected) in Cylinder::ALL.into_iter().zip([-327.68, 327.67, 0.0, -0.0]) {
            check_eq!(
                owner.snapshot().ignition().value_at(cylinder, DataMode::Demo, 0),
                Some(expected)
            );
        }
        for (i, value) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -327.69, 327.68]
            .into_iter()
            .enumerate()
        {
            let at = u64::try_from(i).checked()?.checked_add(1).checked()?;
            check_eq!(
                owner.ingest_ignition(sample(Cylinder::One, value, at, at.checked_add(1).checked()?), at),
                Err(SampleError::InvalidValue)
            );
            let snap = owner.snapshot();
            check_eq!(snap.ignition().quality_at(Cylinder::One, at), Quality::InvalidPayload);
            check_eq!(snap.ignition().value_at(Cylinder::One, DataMode::Demo, at), None);
            check_eq!(snap.ignition().received_at_ms(Cylinder::One), Some(0));
            check_eq!(snap.ignition().sequence(Cylinder::One), at.checked_add(1).checked()?);
        }
        let before = owner.snapshot();
        check!(owner.ingest_ignition_demo([f32::NAN, -1.0, f32::INFINITY, -2.0], 6));
        let after = owner.snapshot();
        check_eq!(after.sequence(), before.sequence().checked_add(1).checked()?);
        check_eq!(after.ignition().status_at_ms(Cylinder::One), 5);
        check_eq!(after.ignition().quality_at(Cylinder::One, 6), Quality::InvalidPayload);
        check_eq!(after.ignition().received_at_ms(Cylinder::Three), Some(0));
        check_eq!(after.ignition().value_at(Cylinder::Two, DataMode::Demo, 6), Some(-1.0));
        check_eq!(after.ignition().value_at(Cylinder::Four, DataMode::Demo, 6), Some(-2.0));
        check!(!owner.ingest_ignition_demo([f32::NAN; 4], 7));
        check_eq!(owner.snapshot(), after);

        Ok(())
    }

    /// Returns success when rejected samples leave state unchanged and recovery respects the fault timestamp.
    ///
    /// # Errors
    ///
    /// Reports a wrong rejection, stale recovery, changed publication or lost valid recovery.
    #[test]
    fn rejection_is_atomic_and_status_time_blocks_old_recovery() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        owner
            .ingest_ignition(sample(Cylinder::One, -2.0, 10, 2), 10)
            .checked()?;
        let before = owner.snapshot();
        for (candidate, now, error) in [
            (sample(Cylinder::One, 1.0, 12, 3), 11, SampleError::Future),
            (sample(Cylinder::One, 1.0, 11, 0), 11, SampleError::OutOfOrder),
            (sample(Cylinder::One, 1.0, 11, 2), 11, SampleError::OutOfOrder),
            (sample(Cylinder::One, 1.0, 10, 3), 11, SampleError::OutOfOrder),
            (sample(Cylinder::One, 1.0, 9, 3), 11, SampleError::OutOfOrder),
            (
                IgnitionSample {
                    source: Source::Unknown,
                    ..sample(Cylinder::One, 1.0, 11, 3)
                },
                11,
                SampleError::Source,
            ),
            (
                IgnitionSample {
                    source: Source::Obd { ecu: 0x7E8, pid: 0x05 },
                    ..sample(Cylinder::One, 1.0, 11, 3)
                },
                11,
                SampleError::Source,
            ),
            (
                IgnitionSample {
                    source: Source::ObdMapDifference { ecu: 0x7E8 },
                    ..sample(Cylinder::One, 1.0, 11, 3)
                },
                11,
                SampleError::Source,
            ),
        ] {
            check_eq!(owner.ingest_ignition(candidate, now), Err(error));
            check_eq!(owner.snapshot(), before);
            check_eq!(owner.snapshot().publication_identity(), before.publication_identity());
        }
        check!(owner.mark_ignition_fault(Cylinder::One, Quality::TransportError, 20));
        let fault = owner.snapshot();
        check_eq!(
            owner.ingest_ignition(sample(Cylinder::One, 0.0, 19, 3), 20),
            Err(SampleError::OutOfOrder)
        );
        for quality in [Quality::Valid, Quality::Stale, Quality::TransportError] {
            check!(!owner.mark_ignition_fault(Cylinder::One, quality, 20));
        }
        check!(!owner.mark_ignition_fault(Cylinder::One, Quality::Unknown, 19));
        check_eq!(owner.snapshot(), fault);
        owner.ingest_ignition(sample(Cylinder::One, 0.0, 20, 3), 20).checked()?;
        check_eq!(
            owner.snapshot().ignition().value_at(Cylinder::One, DataMode::Demo, 20),
            Some(0.0)
        );
        let recovered = owner.snapshot();
        check!(!owner.ingest_ignition_demo([0.0, f32::NAN, f32::NAN, f32::NAN], 20));
        check_eq!(owner.snapshot(), recovered);

        Ok(())
    }

    /// Returns success when clock catch-up leaves invalidated cylinders unavailable until fresh samples arrive.
    ///
    /// # Errors
    ///
    /// Reports an incorrect status, revived stale value or missing fresh sample after reversal.
    #[test]
    fn clock_reversal_is_sticky_until_new_sample() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        check!(owner.ingest_ignition_demo([-1.0; 4], 100));
        owner.tick(200);
        owner.tick(99);
        let invalid = owner.snapshot();
        for cylinder in Cylinder::ALL {
            check_eq!(invalid.ignition().quality_at(cylinder, 200), Quality::InvalidPayload);
            check_eq!(invalid.ignition().value_at(cylinder, DataMode::Demo, 200), None);
            check!(invalid.ignition().status_at_ms(cylinder) >= 100);
        }
        owner.tick(200);
        check_eq!(owner.snapshot().ignition(), invalid.ignition());
        owner
            .ingest_ignition(sample(Cylinder::One, -0.1, 201, 2), 201)
            .checked()?;
        check_eq!(
            owner.snapshot().ignition().value_at(Cylinder::One, DataMode::Demo, 201),
            Some(-0.1)
        );
        check_eq!(
            owner.snapshot().ignition().value_at(Cylinder::Two, DataMode::Demo, 201),
            None
        );

        Ok(())
    }

    /// Returns success when the maximum timestamp remains usable within all three native memory limits.
    ///
    /// # Errors
    ///
    /// Reports incorrect maximum-time observations or exceeded native snapshot and owner size limits.
    #[test]
    fn full_timestamp_range_and_memory_caps_are_preserved() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        owner
            .ingest_ignition(sample(Cylinder::Four, -1.0, u64::MAX, 1), u64::MAX)
            .checked()?;
        check_eq!(
            owner.snapshot().ignition().received_at_ms(Cylinder::Four),
            Some(u64::MAX)
        );
        check_eq!(
            owner
                .snapshot()
                .ignition()
                .value_at(Cylinder::Four, DataMode::Demo, u64::MAX),
            Some(-1.0)
        );
        check_eq!(
            owner.snapshot().ignition().quality_at(Cylinder::Four, u64::MAX - 1),
            Quality::InvalidPayload
        );
        let sizes = [
            size_of::<IgnitionSnapshot>(),
            size_of::<DashboardSnapshot>(),
            size_of::<AcquisitionModel<&dashboard_config::ValidatedConfig>>(),
        ];
        let limits = [128, 4160, 0x4000];
        check!(
            sizes.into_iter().zip(limits).all(|(size, limit)| size <= limit),
            "IgnitionSnapshot, DashboardSnapshot, AcquisitionModel bytes {sizes:?} exceed {limits:?}"
        );
        Ok(())
    }

    /// Returns success when a late sequence overflow aborts the entire batch before any earlier update.
    ///
    /// # Errors
    ///
    /// Reports failure to trap sequence exhaustion, partial publication or lost healthy sibling updates.
    #[test]
    fn batch_preflights_all_required_cylinder_sequences() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        owner
            .ingest_ignition(sample(Cylinder::Four, -1.0, 0, u64::MAX), 0)
            .checked()?;
        let before = owner.snapshot();
        check!(catch_unwind(AssertUnwindSafe(|| { owner.ingest_ignition_demo([-2.0; 4], 1) })).is_err());
        check_eq!(owner.snapshot(), before);
        check_eq!(owner.snapshot().publication_identity(), before.publication_identity());
        check!(owner.ingest_ignition_demo([-2.0, -3.0, -4.0, f32::NAN], 1));
        check_eq!(owner.snapshot().ignition().sequence(Cylinder::One), 1);
        check_eq!(owner.snapshot().ignition().sequence(Cylinder::Four), u64::MAX);
        check_eq!(
            owner.snapshot().ignition().value_at(Cylinder::Four, DataMode::Demo, 1),
            Some(-1.0)
        );

        Ok(())
    }

    /// Returns success when a replacement vehicle owner clears demo data and rejects old publications.
    ///
    /// # Errors
    ///
    /// Reports a rejected replacement, accepted old generation or leaked demo reading.
    #[test]
    fn vehicle_replacement_clears_group_and_rejects_old_owner_publications() -> Result<(), String> {
        let mut demo = AcquisitionModel::demo();
        check!(demo.ingest_ignition_demo([0.0, -2.5, 1.0, -0.1], 10));
        let old = demo.snapshot();
        let mut displayed = old;
        let vehicle = AcquisitionModel::new().snapshot();
        check!(displayed.accept(vehicle));
        check!(!displayed.accept(old));
        for cylinder in Cylinder::ALL {
            check_eq!(displayed.ignition().source(cylinder), IgnitionSource::Unknown);
            check_eq!(displayed.ignition().quality_at(cylinder, 10), Quality::Unsupported);
            check_eq!(displayed.ignition().value_at(cylinder, DataMode::Vehicle, 10), None);
        }

        Ok(())
    }

    /// Returns success when disabled group slots preserve the neighboring scalar rules and peaks.
    ///
    /// # Errors
    ///
    /// Reports invalid fixture setup, rule aliasing or changed scalar peaks after a cylinder fault.
    #[test]
    fn mixed_config_keeps_disabled_group_slots_and_scalar_peaks() -> Result<(), String> {
        use dashboard_config::{
            Channel,
            PeakSelection,
            Placement,
            Span,
            default_config,
            default_ignition_widget,
            default_widget,
            validate,
        };
        use dashboard_core::alarms::{RuleIndex, Status};
        let mut config = default_config();
        config.widgets.clear();
        let first_view = config.views.first().checked()?.clone();
        for id in 2..=8 {
            let mut view = first_view.clone();
            view.id = id;
            config.views.push(view).checked()?;
        }
        for index in 0_u8..64 {
            let placement = Placement {
                column: index.strict_rem(4),
                row: index.strict_rem(8).strict_div(4),
                span: Span::OneByOne,
            };
            let view = index.strict_div(8).strict_add(1);
            let mut widget = if index.is_multiple_of(2) {
                default_ignition_widget(u16::from(index).strict_add(1), view, placement)
            } else {
                default_widget(Channel::Boost, u16::from(index).strict_add(1), view, placement)
            };
            if index.is_multiple_of(2) {
                widget.warning.enabled = false;
            } else {
                widget.warning.enabled = true;
                widget.warning.on_ms = 100;
                widget.warning.trigger = 1.5;
                widget.warning.clear = 1.0;
                widget.advanced.peak_mode = PeakSelection::Maximum;
            }
            config.widgets.push(widget).checked()?;
        }
        let policy = validate(config).checked()?;
        let mut owner = AcquisitionModel::demo_configured(&policy);
        for at in [0, 100] {
            check!(owner.ingest_batch([2.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0], at));
            check!(owner.ingest_ignition_demo([-6.0; 4], at));
            owner.tick(at);
        }
        let snapshot = owner.snapshot();
        for index in 0..64 {
            let rule = RuleIndex::new(index).checked()?;
            if index.is_multiple_of(2) {
                check_eq!(snapshot.rule_status_at(rule, 100), Status::Disabled);
                check_eq!(snapshot.peak_at(rule, 100), None);
            } else {
                check_eq!(snapshot.rule_status_at(rule, 100), Status::Active);
                check_eq!(snapshot.peak_at(rule, 100), Some(2.0));
            }
        }
        check!(owner.mark_ignition_fault(Cylinder::One, Quality::InvalidPayload, 101));
        check_eq!(owner.snapshot().peaks(), snapshot.peaks());

        Ok(())
    }

    /// Returns success when coalesced snapshots stay coherent through the thousandth publication.
    ///
    /// # Errors
    ///
    /// Reports a missing receiver, publisher failure, stalled stream or mixed generation, time, source or value.
    ///
    /// # Panics
    /// Thread creation can fail if the host cannot allocate a worker.
    #[test]
    fn concurrent_group_publications_are_coherent_and_eventually_latest() -> Result<(), String> {
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::watch::Watch;
        let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
        let mut receiver = watch.receiver().checked()?;
        thread::scope(|scope| -> Result<(), String> {
            let producer = scope.spawn(|| -> Result<(), String> {
                let mut owner = AcquisitionModel::demo();
                for sequence in 1..=1_000_u64 {
                    let magnitude = f32::from(u8::try_from(sequence.strict_rem(100)).checked()?);
                    check!(owner.ingest_ignition_demo(
                        [magnitude, -magnitude, magnitude + 1.0, -magnitude - 1.0],
                        sequence.strict_mul(10),
                    ));
                    watch.sender().send(owner.snapshot());
                }
                Ok(())
            });
            let mut displayed = DashboardSnapshot::EMPTY;
            let deadline = Instant::now().checked_add(Duration::from_secs(10)).checked()?;
            while displayed.sequence() < 1_000 {
                check!(Instant::now() < deadline, "group publication stalled");
                if let Some(snapshot) = receiver.try_changed() {
                    check!(displayed.accept(snapshot));
                    let at = displayed.sequence().checked_mul(10).checked()?;
                    let magnitude = f32::from(u8::try_from(displayed.sequence().strict_rem(100)).checked()?);
                    for (cylinder, expected) in
                        Cylinder::ALL
                            .into_iter()
                            .zip([magnitude, -magnitude, magnitude + 1.0, -magnitude - 1.0])
                    {
                        check_eq!(displayed.ignition().sequence(cylinder), displayed.sequence());
                        check_eq!(displayed.ignition().received_at_ms(cylinder), Some(at));
                        check_eq!(displayed.ignition().status_at_ms(cylinder), at);
                        check_eq!(
                            displayed.ignition().value_at(cylinder, DataMode::Demo, at),
                            Some(expected)
                        );
                        check_eq!(displayed.ignition().source(cylinder), IgnitionSource::Demo);
                    }
                } else {
                    thread::yield_now();
                }
            }
            producer.join().map_err(|_panic| String::from("publisher panicked"))?
        })
    }

    /// Returns success when each cylinder follows its bounded eight-second phase even at maximum uptime.
    ///
    /// # Errors
    ///
    /// Reports a phase, period, sign, finiteness or range mismatch at the sampled times.
    #[test]
    fn demo_generator_is_bounded_and_uses_independent_elapsed_time_phases() -> Result<(), String> {
        use dashboard_core::demo::ignition_values;
        check_eq!(
            ignition_values(0).map(f32::to_bits),
            [0.0, 0.0, -4.2, -2.7].map(f32::to_bits)
        );
        check_eq!(
            ignition_values(8_000).map(f32::to_bits),
            ignition_values(0).map(f32::to_bits)
        );
        check_eq!(ignition_values(4_000)[0].to_bits(), (-6.0_f32).to_bits());
        check_eq!(ignition_values(7_000)[0].to_bits(), 0.5_f32.to_bits());
        for at in [0, 2_001, 4_000, 7_999, u64::MAX - 1, u64::MAX] {
            for value in ignition_values(at) {
                check!(value.is_finite() && (-6.0..=1.0).contains(&value));
            }
        }

        Ok(())
    }
}
