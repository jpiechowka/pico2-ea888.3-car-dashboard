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
//! Configuration-bound sample admission, freshness, polling periods and warning run identity.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise real scheduling, sampling and reset with validated configurations.
    use core::ptr;

    use dashboard_config::*;
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::alarms::{RuleIndex, Status};
    use dashboard_host_validation::diagnostics::CanFrame;
    use dashboard_host_validation::diagnostics::client::TxAction;
    use dashboard_host_validation::diagnostics::session::Session;
    use dashboard_host_validation::samples::{Quality, Quantity, Sample, SampleError, SensorId, Source};

    use super::checks::{Checked as _, check, check_eq};

    /// Compare the producer proof with every actual frame in a minute of empty and synthetic service.
    ///
    /// # Errors
    /// Returns an error on missing owner identity, overlooked expiry/reset or unexpected duplicate.
    #[test]
    fn producer_proof_tracks_every_idle_demo_and_wired_publication() -> Result<(), String> {
        use dashboard_core::demo;
        use dashboard_core::diagnostics::service::{OfflinePort, Profile, Vehicle};

        let config = validate(default_config()).checked()?;
        for (synthetic, step, expected) in [(false, 100, 30), (true, 10, 6000)] {
            let mut model = if synthetic {
                AcquisitionModel::demo_configured(&config)
            } else {
                AcquisitionModel::configured(&config, 0x7E8)
            };
            let mut previous = None;
            let mut sends = 0_u32;
            for now in (0..60_000).step_by(step) {
                if synthetic {
                    check!(model.ingest_batch(demo::values(now), now));
                    check!(model.ingest_ignition_demo(demo::ignition_values(now), now));
                }
                model.tick(now);
                let proof = model.publication_identity().checked()?;
                check_eq!(Some(proof), model.snapshot().publication_identity());
                if previous != Some(proof) {
                    previous = Some(proof);
                    sends += 1;
                }
            }
            check_eq!(sends, expected);
            check!(model.reset_statistics(1));
            check!(model.publication_identity() != previous);
            check_eq!(model.publication_identity(), model.snapshot().publication_identity());
        }
        let mut wired = Vehicle::new(OfflinePort::disconnected(), Profile::UNQUALIFIED, 0).checked()?;
        let first = wired.publication_identity().checked()?;
        check_eq!(Some(first), wired.snapshot().publication_identity());
        check!(wired.reset_statistics(1));
        check!(Some(first) != wired.publication_identity());
        check_eq!(wired.publication_identity(), wired.snapshot().publication_identity());
        Ok(())
    }

    /// Completes `tx` on `session` at `now` ms, then injects single-frame `data` from 0x7E8 one ms later.
    ///
    /// Uses transport epoch 1 with a maximum of seven single-frame payload bytes.
    ///
    /// # Errors
    /// Returns a rejected frame, out-of-range length or missing transaction result.
    fn respond(
        session: &mut Session<'_>,
        tx: TxAction,
        data: &[u8],
        now: u64,
    ) -> Result<(), String> {
        check!(session.tx_completed(tx.token, now).checked()?.is_none());
        let mut frame = [0; 8];
        frame[0] = u8::try_from(data.len()).checked()?;
        frame
            .get_mut(1..)
            .checked()?
            .get_mut(..data.len())
            .checked()?
            .copy_from_slice(data);
        check!(
            session
                .receive(
                    &CanFrame::new(0x7E8, &frame).checked()?,
                    1,
                    now.checked_add(1).checked()?
                )
                .checked()?
                .is_none()
        );
        Ok(())
    }

    /// Statistics resets retain the exact immutable config and its shortened freshness/alarm deadline.
    ///
    /// # Errors
    /// Returns an error on a configuration change across reset or a mismatched producer snapshot.
    #[test]
    fn immutable_configuration_survives_statistics_resets_and_limits_snapshot_freshness() -> Result<(), String> {
        let mut document = default_config();
        document.sources.get_mut(Channel::Water.index()).checked()?.freshness_ms = 100;
        let config = validate(document).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        for at in (0..=1500).step_by(50) {
            check!(model.ingest_batch([1.0, 90.0, 120.0, 80.0, 30.0, 750.0, 13.8, 1.0], at));
        }
        let snapshot = model.snapshot();
        let water_rule = RuleIndex::new(
            config
                .config()
                .widgets
                .iter()
                .position(|w| w.channel == Channel::Water.into())
                .checked()?,
        )
        .checked()?;
        check_eq!(snapshot.value_at(SensorId::Water, 1600), Some(120.0));
        check_eq!(snapshot.quality(SensorId::Water, 1601), Quality::Stale);
        check!(snapshot.rule_active_at(water_rule, 1600));
        check!(!snapshot.rule_active_at(water_rule, 1601));
        check!(model.reset_statistics(7));
        check!(ptr::eq(
            ptr::from_ref(model.configuration().checked()?),
            ptr::from_ref(&config)
        ));
        check_eq!(model.snapshot().quality(SensorId::Water, 1601), Quality::Stale);
        Ok(())
    }

    /// Gaps beyond configured freshness restart alarm dwell instead of accumulating separated observations.
    ///
    /// # Errors
    /// Returns an error on an alarm dwell that spans a gap outside the configured freshness limit.
    #[test]
    fn tightened_freshness_breaks_alarm_dwell_across_measurement_gaps() -> Result<(), String> {
        let mut document = default_config();
        document.sources.get_mut(Channel::Water.index()).checked()?.freshness_ms = 100;
        let config = validate(document).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        for at in [0, 1000, 2000] {
            check!(model.ingest_batch([1.0, 90.0, 120.0, 80.0, 30.0, 750.0, 13.8, 1.0], at));
        }
        let water_rule = RuleIndex::new(
            config
                .config()
                .widgets
                .iter()
                .position(|w| w.channel == Channel::Water.into())
                .checked()?,
        )
        .checked()?;
        check_eq!(model.snapshot().rule_status_at(water_rule, 2000), Status::Pending);
        Ok(())
    }

    /// Candidate, disabled and differently routed channels reject legacy live samples without publishing values.
    ///
    /// # Errors
    /// Returns an error on a candidate or disabled route entering the live schedule.
    #[test]
    fn configured_candidates_disabled_and_other_routes_reject_old_live_sources() -> Result<(), String> {
        for source in [
            definition(DefinitionId::SimosCoolant11cd).source(Channel::Water),
            ChannelSource {
                poll: Poll::Off,
                ..*default_config().sources.get(Channel::Water.index()).checked()?
            },
            ChannelSource {
                route: Route::Physical11 {
                    request: 0x700,
                    response: 0x708,
                },
                ..*default_config().sources.get(Channel::Water.index()).checked()?
            },
        ] {
            let mut document = default_config();
            *document.sources.get_mut(Channel::Water.index()).checked()? = source;
            let config = validate(document).checked()?;
            let mut model = AcquisitionModel::configured(&config, 0x7E8);
            check_eq!(
                model.ingest_sample(
                    Sample {
                        value: Quantity::CoolantC(90.0),
                        received_at_ms: 1,
                        sequence: 1,
                        source: Source::Obd { ecu: 0x7E8, pid: 5 }
                    },
                    1
                ),
                Err(SampleError::Source)
            );
            check_eq!(model.snapshot().value_at(SensorId::Water, 1), None);
        }
        Ok(())
    }

    /// Selected poll periods bound both successful and failed retries while configuration survives epoch/reset changes.
    ///
    /// # Errors
    /// Returns an error on a read or retry admitted outside the selected period.
    #[test]
    fn selected_period_bounds_success_and_retry_admission_across_new_epochs() -> Result<(), String> {
        let mut document = default_config();
        for source in &mut document.sources {
            source.poll = Poll::Off;
        }
        document.sources.get_mut(Channel::Water.index()).checked()?.poll = Poll::EveryMs(5000);
        let config = validate(document).checked()?;
        let mut session = Session::configured(0x7E8, 1, &config).checked()?;
        let discovery = session.poll(0).checked()?.checked()?;
        respond(&mut session, discovery, &[0x41, 0, 0x08, 0, 0, 0], 0)?; // only PID05
        let sample = session.poll(21).checked()?.checked()?;
        respond(&mut session, sample, &[0x41, 5, 130], 21)?;
        check!(session.poll(5021).checked()?.is_none());
        let retry = session.poll(5022).checked()?.checked()?;
        respond(&mut session, retry, &[0x7F, 0x01, 0x22], 5022)?;
        check!(session.poll(10022).checked()?.is_none());
        check!(session.poll(10023).checked()?.is_some());
        session.transport_fault(10024).checked()?;
        session.change_epoch(2, 10025).checked()?;
        check!(ptr::eq(
            ptr::from_ref(session.configuration().checked()?),
            ptr::from_ref(&config)
        ));
        check!(session.reset_statistics(9));
        check!(ptr::eq(
            ptr::from_ref(session.configuration().checked()?),
            ptr::from_ref(&config)
        ));
        Ok(())
    }

    /// Disabled sources plus an unqualified lambda candidate produce no diagnostic discovery or sample queries.
    ///
    /// # Errors
    /// Returns an error on an unexpected request without an eligible configured channel.
    #[test]
    fn all_disabled_or_candidate_configuration_emits_no_diagnostic_queries() -> Result<(), String> {
        let mut document = default_config();
        for source in &mut document.sources {
            source.poll = Poll::Off;
        }
        document.sources.get_mut(Channel::Lambda.index()).checked()?.poll = Poll::EveryMs(500);
        let config = validate(document).checked()?;
        let mut session = Session::configured(0x7E8, 1, &config).checked()?;
        for now in [0, 1000, 10_000, 100_000] {
            check!(session.poll(now).checked()?.is_none());
        }
        Ok(())
    }

    /// Rejected warning acknowledgment is published; communication epoch changes preserve warning run identity.
    ///
    /// # Errors
    /// Returns an error on a lost warning receipt or incorrect session state.
    #[test]
    fn session_warning_command_result_and_run_survive_communication_epoch() -> Result<(), String> {
        use dashboard_host_validation::warning_state::WarningCommand;
        let validated = validate(default_config()).checked()?;
        let mut session = Session::configured(0x7E8, 1, &validated).checked()?;
        let run = session.snapshot().warning_run_id().checked()?;
        let result = session.apply_warning_command(
            WarningCommand {
                request_id: 1,
                run_id: run,
                observed_event_serial: 0,
                rules: u64::MAX,
            },
            0,
        );
        check_eq!(result.accepted, 0);
        check_eq!(result.rejected, u64::MAX);
        check_eq!(session.snapshot().warning_command_result(), result);
        session.transport_fault(1).checked()?;
        session.change_epoch(2, 2).checked()?;
        check_eq!(session.snapshot().warning_run_id(), Some(run));
        Ok(())
    }
}
