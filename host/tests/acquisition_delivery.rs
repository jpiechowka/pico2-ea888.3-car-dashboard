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
//! Producer-owned sample/statistics/reset publication under coalescing and concurrent watch delivery.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Compare the producer state with coalesced and concurrent watch observations.
    use core::time::Duration;
    use std::thread;
    use std::time::Instant;

    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot, ResetRequests, SensorId};
    use dashboard_host_validation::sensor_state::{PeakMode, SensorState};
    use dashboard_host_validation::view_config::ValidatedConfig;
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
    use embassy_sync::signal::Signal;
    use embassy_sync::watch::Watch;

    use super::checks::{Checked as _, check, check_eq};

    /// A high sample overwritten in the watch remains in producer extrema while the receiver gets the latest current
    /// value.
    ///
    /// # Errors
    /// Returns an error on a lost inter-frame maximum or delivery of an outdated current sample.
    #[test]
    fn between_frame_peak_survives_coalesced_publication() -> Result<(), String> {
        let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
        let sender = watch.sender();
        let mut receiver = watch.receiver().checked()?;
        let mut model = AcquisitionModel::demo();
        for (at, value) in [(0, 1.0), (20, 2.0), (30, 1.0)] {
            check!(model.ingest_batch([value; 8], at));
            sender.send(model.snapshot());
        }
        let snapshot = receiver.try_changed().checked()?;
        check_eq!(snapshot.sensor(SensorId::Oil).maximum(), Some(2.0));
        check_eq!(snapshot.sensor(SensorId::Oil).value(), Some(1.0));
        check!(receiver.try_changed().is_none());
        Ok(())
    }

    /// Multiple regular/irregular receiver schedules yield the same producer statistics as the direct sensor reference.
    ///
    /// # Errors
    /// Returns an error on a statistics difference between sparse and frequent display polls.
    #[test]
    fn display_cadence_never_changes_statistics() -> Result<(), String> {
        for periods in [&[50][..], &[25][..], &[16, 17, 17][..], &[1, 250, 37, 3, 1000][..]] {
            let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
            let mut receiver = watch.receiver().checked()?;
            let mut model = AcquisitionModel::demo();
            let mut reference = SensorState::new();
            let mut display = DashboardSnapshot::EMPTY;
            let mut next_read = 0;
            let mut reads = 0_usize;
            for at in 0..=130_000_u64 {
                let value = if at.strict_rem(1130) == 20 {
                    125.0
                } else {
                    f32::from(u16::try_from(at.strict_rem(2510)).checked()?) / 100.0 - 10.0
                };
                if at.is_multiple_of(10) {
                    check!(reference.ingest(value, at, PeakMode::Maximum));
                    check!(model.ingest_batch([value; 8], at));
                    watch.sender().send(model.snapshot());
                }
                if at >= next_read {
                    if let Some(snapshot) = receiver.try_changed() {
                        check!(display.accept(snapshot));
                    }
                    check_eq!(*display.sensor(SensorId::Oil), reference.snapshot());
                    next_read += *periods.get(reads.checked_rem(periods.len()).checked()?).checked()?;
                    reads += 1;
                }
            }
            match *periods {
                [50] => check_eq!(reads, 2601),
                [25] => check_eq!(reads, 5201),
                [16, 17, 17] => check_eq!(reads, 7801),
                _ => {}
            }
            if let Some(snapshot) = receiver.try_changed() {
                check!(display.accept(snapshot));
            }
            check_eq!(*display.sensor(SensorId::Oil), reference.snapshot());
            check_eq!(display.sensor(SensorId::Oil).maximum(), Some(125.0));
            check_eq!(display.sensor(SensorId::Oil).history().count(), 60);
        }
        Ok(())
    }

    /// Only the latest issued reset generation acknowledges once; unsolicited, older and future acknowledgments fail.
    ///
    /// # Panics
    /// Fails if a superseded reset reports success.
    #[test]
    fn reset_success_waits_for_the_latest_requested_generation() {
        let mut requests = ResetRequests::default();
        assert!(!requests.acknowledge(0));
        assert!(!requests.acknowledge(1));
        assert_eq!(requests.request(), 1);
        assert!(!requests.acknowledge(0));
        assert!(!requests.acknowledge(2));
        assert_eq!(requests.request(), 2);
        assert!(!requests.acknowledge(1));
        assert!(requests.acknowledge(2));
        assert!(!requests.acknowledge(2));
    }

    /// Invalid/old batches preserve state; a partial-valid batch can later fill its rejected channel without replaying
    /// others.
    ///
    /// # Panics
    /// Fails if rejected samples alter the last accepted reading.
    #[test]
    fn invalid_and_out_of_order_samples_are_isolated_per_channel() {
        let mut model = AcquisitionModel::demo();
        assert!(model.ingest_batch([5.0; 8], 100));
        let before = model.snapshot();
        for (values, at) in [
            ([f32::NAN; 8], 101),
            ([f32::INFINITY; 8], 102),
            ([9.0; 8], 100),
            ([9.0; 8], 99),
        ] {
            assert!(!model.ingest_batch(values, at));
            assert_eq!(model.snapshot(), before);
        }
        assert!(model.ingest_batch([f32::NAN, -20.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0], 103));
        let after = model.snapshot();
        assert_eq!(after.sequence(), 2);
        assert_eq!(after.sensor(SensorId::Boost), before.sensor(SensorId::Boost));
        assert_eq!(after.sensor(SensorId::Oil).minimum(), Some(-20.0));
        // Retry can fill the one channel without reaccepting the others' timestamp.
        assert!(model.ingest_batch([2.0; 8], 103));
        assert_eq!(model.snapshot().sensor(SensorId::Boost).value(), Some(2.0));
        assert_eq!(model.snapshot().sensor(SensorId::Oil), after.sensor(SensorId::Oil));
    }

    /// Coalesced reset commands apply atomically, preserve sample identity and prevent replay/old publication from
    /// restoring history.
    ///
    /// # Errors
    /// Returns an error on a reset receipt paired with statistics from a different generation.
    #[test]
    fn reset_generation_is_acknowledged_atomically_and_replays_do_nothing() -> Result<(), String> {
        let commands = Signal::<CriticalSectionRawMutex, u64>::new();
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0; 8], 0));
        check!(model.ingest_batch([20.0; 8], 10));
        check!(model.ingest_batch([2.0; 8], 20));
        let old = model.snapshot();
        commands.signal(1);
        commands.signal(2);
        check!(model.reset_statistics(commands.try_take().checked()?));
        check!(commands.try_take().is_none());
        let reset = model.snapshot();
        check_eq!(reset.sequence(), old.sequence());
        check_eq!(reset.reset_generation(), 2);
        let oil = reset.sensor(SensorId::Oil);
        check_eq!(oil.value(), Some(2.0));
        check_eq!(oil.maximum(), Some(2.0));
        check_eq!(oil.get_average(), None);
        check_eq!(oil.history().count(), 0);
        check!(!oil.is_new_peak_at(20));
        check!(!model.reset_statistics(2));
        check!(!model.reset_statistics(1));
        check_eq!(model.snapshot(), reset);
        let mut display = old;
        check!(display.accept(reset));
        check!(!display.accept(old));
        check!(!display.accept(reset));
        check!(model.ingest_batch([3.0; 8], 30));
        check!(display.accept(model.snapshot()));
        check_eq!(display.sensor(SensorId::Oil).maximum(), Some(3.0));
        check!(model.reset_statistics(u64::MAX));
        check!(!model.reset_statistics(0));
        Ok(())
    }

    /// Immutable snapshots evaluate peak/trend expiry against reader time, with exact boundaries and future-time
    /// rejection.
    ///
    /// # Panics
    /// Fails if indicators remain fresh past their deadline.
    #[test]
    fn snapshot_indicators_expire_without_a_new_measurement() {
        let mut model = AcquisitionModel::demo();
        for at in (0_u16..=4000).step_by(200) {
            assert!(model.ingest_batch([f32::from(at); 8], u64::from(at)));
        }
        let snapshot = model.snapshot();
        let oil = snapshot.sensor(SensorId::Oil);
        assert_eq!(oil.get_trend_at(4000), Some(true));
        assert_eq!(oil.get_trend_at(6000), Some(true));
        assert_eq!(oil.get_trend_at(6001), None);
        assert_eq!(oil.get_trend_at(3999), None);
        assert!(oil.is_new_peak_at(4749));
        assert!(!oil.is_new_peak_at(4750));
        assert!(!oil.is_new_peak_at(3999));
        assert!(!DashboardSnapshot::EMPTY.sensor(SensorId::Oil).is_new_peak_at(0));
        assert_eq!(DashboardSnapshot::EMPTY.sensor(SensorId::Oil).get_trend_at(0), None);
    }

    /// A concurrent publisher reaches its latest sequence within a bounded wait and never exposes mixed-channel
    /// generations.
    ///
    /// # Errors
    /// Returns an error on a thread failure, torn snapshot or missing final publication.
    #[test]
    fn concurrent_watch_publication_is_coherent_and_eventually_latest() -> Result<(), String> {
        let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
        let mut receiver = watch.receiver().checked()?;

        thread::scope(|scope| {
            let producer = scope.spawn(|| {
                let mut model = AcquisitionModel::demo();
                for i in 1..=10_000_u16 {
                    check!(model.ingest_batch([f32::from(i); 8], u64::from(i) * 10));
                    watch.sender().send(model.snapshot());
                }
                Ok::<(), String>(())
            });
            let mut display = DashboardSnapshot::EMPTY;
            let started = Instant::now();
            while display.sequence() < 10_000 {
                check!(started.elapsed() < Duration::from_secs(10), "publication stalled");
                if let Some(snapshot) = receiver.try_changed() {
                    check!(display.accept(snapshot));
                    for sensor in display.sensors() {
                        check_eq!(
                            sensor.value(),
                            Some(f32::from(u16::try_from(display.sequence()).checked()?))
                        );
                        check_eq!(sensor.sampled_at_ms(), Some(display.sequence() * 10));
                        check_eq!(
                            sensor.maximum(),
                            Some(f32::from(u16::try_from(display.sequence()).checked()?))
                        );
                        check_eq!(sensor.minimum(), Some(1.0));
                    }
                } else {
                    thread::yield_now();
                }
            }
            producer
                .join()
                .map_err(|cause| format!("publisher panicked: {cause:?}"))??;
            Ok::<(), String>(())
        })?;
        Ok(())
    }

    /// Guards snapshot copy and single-owner model sizes; native limits do not establish physical stack high-water.
    ///
    /// # Panics
    /// Fails if the publication slot exceeds its storage budget.
    #[test]
    fn publication_copy_and_single_owner_storage_have_fixed_bounds() {
        assert!(
            // Traced Task5 ARM snapshot4144 B, rounded guard4160 B.
            size_of::<DashboardSnapshot>() <= 4160,
            "snapshot {} B",
            size_of::<DashboardSnapshot>()
        );
        // One engine shares storage with the historical replay engine; no config copy.
        assert!(size_of::<AcquisitionModel<&ValidatedConfig>>() <= 12_288 + 4096);
    }

    /// Public manually assembled snapshots lack deduplication identity without falsely reporting issuer exhaustion.
    ///
    /// # Panics
    /// Fails if a snapshot without provenance invents diagnostics.
    #[test]
    fn untracked_public_snapshots_do_not_invent_diagnostic_events() {
        use dashboard_host_validation::cache_diagnostics::CacheExhaustionSeen;
        let mut seen = CacheExhaustionSeen::new();
        let mut snapshot = DashboardSnapshot::EMPTY;
        let mut state = SensorState::new();
        assert!(state.update_at(10.0, false, 0));
        state.reset_graph();
        snapshot.sensors_mut()[0] = state.snapshot();
        assert_eq!(snapshot.sensors()[0].graph_cache_identity(), None);
        assert_eq!(seen.observe(snapshot.cache_exhaustion_status()).causes().count(), 0);
        assert_eq!(
            snapshot.publication_identity(),
            DashboardSnapshot::EMPTY.publication_identity()
        );
    }

    /// Timer-only history publication reaches the receiver without advancing accepted sample identity or permitting
    /// duplicate delivery.
    ///
    /// # Panics
    /// Fails if a timer-only update is treated as a fresh sample.
    #[test]
    fn timer_only_publication_is_accepted_without_advancing_sample_identity() {
        let mut model = AcquisitionModel::demo();
        assert!(model.ingest_batch([1.0; 8], 0));
        let mut displayed = model.snapshot();
        model.tick(2_000);
        let scrolled = model.snapshot();
        assert_eq!(scrolled.sequence(), displayed.sequence());
        assert_eq!(scrolled.metadata(), displayed.metadata());
        assert!(displayed.accept(scrolled), "timer changes must reach the receiver");
        assert!(!displayed.accept(scrolled), "duplicate publication remains suppressed");
    }

    /// Freshness gaps retain earlier qualified buckets and raw extrema until normal eviction, then admit a new
    /// recovered sample.
    ///
    /// # Errors
    /// Returns an error on a gap that reuses a stale sample or destroys earlier qualified data.
    #[test]
    fn freshness_gap_preserves_prior_qualified_buckets_until_eviction() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0; 8], 0));
        check!(model.ingest_batch([2.0; 8], 2_000));
        check!(model.ingest_batch([3.0; 8], 4_000));
        let before = model.snapshot();
        model.tick(8_000);
        let gap = model.snapshot();
        check_eq!(gap.metadata(), before.metadata());
        check_eq!(gap.sensors()[1].history().bounds(), Some((1.0, 3.0)));
        check_eq!(gap.sensors()[1].history().iter().last().checked()?.1, None);
        check!(model.ingest_batch([4.0; 8], 8_001));
        let recovered = model.snapshot();
        check_eq!(recovered.sensors()[1].history().count(), 4);
        check_eq!(recovered.sensors()[1].minimum(), Some(1.0));
        Ok(())
    }

    /// Two unit views share canonical channel history; a replacement owner starts empty and blocks older-owner
    /// publication.
    ///
    /// # Errors
    /// Returns an error on divergent raw histories for two presentations of the same channel.
    #[test]
    fn configured_dual_units_share_channel_history_and_new_owner_clears_it() -> Result<(), String> {
        use dashboard_host_validation::view_config::{Channel, Readout, default_config, validate};
        let mut raw = default_config();
        *raw.history_seconds.get_mut(Channel::Lambda.index()).checked()? = 10;
        let placement = raw.widgets.first().checked()?.placement;
        let id = raw.widgets.first().checked()?.id;
        let mut twin = raw
            .widgets
            .iter()
            .find(|w| w.channel == Channel::Lambda.into())
            .checked()?
            .clone();
        twin.placement = placement;
        twin.id = id;
        twin.display.afr = (!twin.display.afr.enabled()).into();
        twin.advanced.readout = if twin.display.afr.enabled() {
            Readout::Afr
        } else {
            Readout::Lambda
        };
        *raw.widgets.first_mut().checked()? = twin;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        check!(model.ingest_batch([1.0; 8], 0));
        check!(model.ingest_batch([2.0; 8], 167));
        let snapshot = model.snapshot();
        check_eq!(snapshot.sensors()[7].history().duration_seconds(), 10);
        check_eq!(
            snapshot.sensors()[7].history().iter().collect::<Vec<_>>(),
            [(0, Some(1.0)), (167, Some(2.0))]
        );
        check_eq!(
            config
                .config()
                .widgets
                .iter()
                .filter(|w| w.channel == Channel::Lambda.into())
                .count(),
            2
        );
        let mut replacement = AcquisitionModel::demo_configured(&config);
        let empty = replacement.snapshot();
        check_eq!(empty.sensors()[7].history().bounds(), None);
        let mut displayed = snapshot;
        check!(displayed.accept(empty), "new run can begin with sequence zero");
        check!(!displayed.accept(snapshot), "old run cannot replace new run");
        check!(replacement.ingest_batch([3.0; 8], 0));
        check!(displayed.accept(replacement.snapshot()));
        Ok(())
    }
}
