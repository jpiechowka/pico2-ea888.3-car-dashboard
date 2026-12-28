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
//! Synthetic OBD scheduler transactions, source-qualified samples and per-PID timing/failure conservation.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use dashboard_config::ValidatedConfig;
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::diagnostics::CanFrame;
    use dashboard_host_validation::diagnostics::client::TransactionError;
    use dashboard_host_validation::diagnostics::session::{Session, SessionError};
    use dashboard_host_validation::samples::{Quality, SensorId};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a standard 0x7E8 single-frame positive `pid` reply containing `bytes`.
    ///
    /// # Errors
    /// Rejects bodies over five bytes or an invalid frame.
    fn reply(
        pid: u8,
        bytes: &[u8],
    ) -> Result<CanFrame, String> {
        let mut data = [0; 8];
        data[0] = u8::try_from(bytes.len()).checked()?.checked_add(2).checked()?;
        data[1] = 0x41;
        data[2] = pid;
        data.get_mut(3..3_usize.checked_add(bytes.len()).checked()?)
            .checked()?
            .copy_from_slice(bytes);
        CanFrame::new(0x7E8, &data).checked()
    }
    /// Returns success if polling `session` at `at` milliseconds issues the due OBD `pid` and its TX
    /// completes one millisecond later without another send.
    ///
    /// # Errors
    /// Reports an invalid poll, wrong PID or rejected transmission.
    fn begin(
        session: &mut Session<'_>,
        at: u64,
        pid: u8,
    ) -> Result<(), String> {
        let tx = session.poll(at).checked()?.ok_or("request due")?;
        check_eq!(tx.frame.data().get(..3).checked()?, &[2, 1, pid]);
        check_eq!(tx.frame.id(), 0x7E0);
        check_eq!(
            session.tx_completed(tx.token, at.checked_add(1).checked()?),
            Ok(None),
            "no additional transmission"
        );
        Ok(())
    }
    /// Returns success after sending the due `pid` in synthetic `session` at `at` milliseconds and
    /// injecting `bytes` in an epoch-one reply two milliseconds later.
    ///
    /// # Errors
    /// Reports an unexpected transmission or rejected reply.
    fn exchange(
        session: &mut Session<'_>,
        at: u64,
        pid: u8,
        bytes: &[u8],
    ) -> Result<(), String> {
        begin(session, at, pid)?;
        check_eq!(
            session
                .receive(&reply(pid, bytes)?, 1, at.checked_add(2).checked()?)
                .checked()?,
            None
        );
        Ok(())
    }
    /// Returns success after `session` receives three capability pages at 0, 22 and 44 ms advertising
    /// coolant, intake, voltage and oil PIDs.
    ///
    /// # Errors
    /// Fails on the first invalid capability exchange.
    fn discover(session: &mut Session<'_>) -> Result<(), String> {
        exchange(session, 0, 0, &0x0802_0001_u32.to_be_bytes())?; // 05, 0F, 20
        exchange(session, 22, 0x20, &1_u32.to_be_bytes())?; // 40
        exchange(session, 44, 0x40, &0x4000_0010_u32.to_be_bytes())?; // 42, 5C
        Ok(())
    }

    /// Returns success if discovery precedes fair supported polling, decoded values retain their sources
    /// and proprietary channels stay unavailable.
    ///
    /// # Errors
    /// Discovery order, decoded values, source attribution or scheduling differs from the scripted replies.
    #[test]
    fn discovery_precedes_fair_supported_queries_and_samples_keep_sources() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        check_eq!(session.snapshot().quality(SensorId::Water, 0), Quality::Unknown);
        discover(&mut session)?;
        exchange(&mut session, 66, 5, &[135])?;
        exchange(&mut session, 88, 0x0F, &[70])?;
        exchange(&mut session, 110, 0x42, &[0x36, 0xB0])?;
        exchange(&mut session, 132, 0x5C, &[140])?;
        let snapshot = session.snapshot();
        for (id, value) in [
            (SensorId::Water, 95.0),
            (SensorId::Iat, 30.0),
            (SensorId::Oil, 100.0),
            (SensorId::Battery, 14.0),
        ] {
            check_eq!(snapshot.value_at(id, 134), Some(value));
        }
        for id in [SensorId::Boost, SensorId::Dsg, SensorId::Egt, SensorId::Lambda] {
            check_eq!(snapshot.value_at(id, 134), None);
            check_eq!(snapshot.quality(id, 134), Quality::Unknown);
        }
        check_eq!(session.poll(611).checked()?, None);
        begin(&mut session, 612, 0x42)?;
        check_eq!(session.poll(613).checked()?, None); // one outstanding
        check_eq!(session.counters().completed, 7);
        Ok(())
    }

    /// Returns success if missing continuation marks only proven generic channels unsupported and retains a
    /// valid zero coolant value.
    ///
    /// # Errors
    /// A missing continuation mislabeled an unproven channel.
    #[test]
    fn absent_continuation_marks_only_proven_unsupported_channels() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        exchange(&mut session, 0, 0, &0x0800_0000_u32.to_be_bytes())?; // coolant only
        let snapshot = session.snapshot();
        for id in [SensorId::Iat, SensorId::Oil, SensorId::Battery] {
            check_eq!(snapshot.quality(id, 2), Quality::Unsupported);
        }
        check_eq!(snapshot.quality(SensorId::Water, 2), Quality::Unknown);
        exchange(&mut session, 22, 5, &[40])?;
        check_eq!(session.snapshot().value_at(SensorId::Water, 24), Some(0.0));
        for now in 25..1024 {
            check_eq!(session.poll(now).checked()?, None);
        }
        begin(&mut session, 1024, 5)?;
        Ok(())
    }

    /// Returns success if a failed page leaves unknown support unresolved and gives advertised channels a
    /// turn before retry.
    ///
    /// # Errors
    /// A failed page changed known support or prevented a due measurement.
    #[test]
    fn failed_capability_page_does_not_starve_known_channels_or_claim_unsupported() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        exchange(&mut session, 0, 0, &0x0800_0001_u32.to_be_bytes())?;
        begin(&mut session, 22, 0x20)?;
        check_eq!(session.poll(524).checked()?, None); // first-response timeout
        check_eq!(session.snapshot().quality(SensorId::Oil, 524), Quality::Unknown);
        check_eq!(session.poll(1523).checked()?, None); // bounded quiet interval
        // A failed page cannot starve channels already advertised on earlier pages.
        exchange(&mut session, 1524, 5, &[130])?;
        exchange(&mut session, 1546, 0x20, &0_u32.to_be_bytes())?;
        check_eq!(session.snapshot().value_at(SensorId::Water, 1548), Some(90.0));
        check_eq!(session.counters().timeouts, 1);
        Ok(())
    }

    /// Returns success if timeout and wrong-width replies revoke live quality and history without replacing
    /// last-good raw statistics.
    ///
    /// # Errors
    /// An invalid refresh retained current quality or changed the last good statistics.
    #[test]
    fn timeout_and_malformed_refresh_invalidate_without_corrupting_last_good_statistics() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        exchange(&mut session, 0, 0, &0x0800_0000_u32.to_be_bytes())?;
        exchange(&mut session, 22, 5, &[130])?;
        let before = session.snapshot();
        begin(&mut session, 1024, 5)?;
        check_eq!(session.poll(1526), Ok(None), "expired response enters backoff");
        let failed = session.snapshot();
        check_eq!(failed.value_at(SensorId::Water, 1526), None);
        check_eq!(failed.quality(SensorId::Water, 1526), Quality::TransportError);
        let old = before.sensor(SensorId::Water);
        let water = failed.sensor(SensorId::Water);
        check_eq!(
            (
                water.value(),
                water.minimum(),
                water.maximum(),
                water.get_average(),
                water.sampled_at_ms()
            ),
            (
                old.value(),
                old.minimum(),
                old.maximum(),
                old.get_average(),
                old.sampled_at_ms()
            )
        );
        check_eq!(water.history().bounds(), None, "fault invalidates connectivity");
        begin(&mut session, 2526, 5)?;
        check_eq!(
            session.receive(&reply(5, &[140, 0])?, 1, 2528),
            Ok(None),
            "no additional transmission"
        ); // bad decoder width
        check_eq!(
            session.snapshot().quality(SensorId::Water, 2528),
            Quality::InvalidPayload
        );
        let snapshot = session.snapshot();
        let malformed = snapshot.sensor(SensorId::Water);
        check_eq!(
            (
                malformed.value(),
                malformed.minimum(),
                malformed.maximum(),
                malformed.get_average(),
                malformed.sampled_at_ms()
            ),
            (
                old.value(),
                old.minimum(),
                old.maximum(),
                old.get_average(),
                old.sampled_at_ms()
            )
        );
        check_eq!(malformed.history().bounds(), None);
        exchange(&mut session, 3528, 5, &[140])?;
        check_eq!(session.snapshot().value_at(SensorId::Water, 3530), Some(100.0));
        check_eq!(session.counters().malformed, 1);
        Ok(())
    }

    /// Returns success if wire faults block polling until a newer epoch and old replies cannot restore
    /// samples or repeat reset acknowledgment.
    ///
    /// # Errors
    /// A stale epoch admitted a query, completion or sample after wire loss.
    #[test]
    fn known_wire_loss_blocks_queries_until_a_new_epoch_and_late_replies_cannot_restore_data() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        exchange(&mut session, 0, 0, &0x0800_0000_u32.to_be_bytes())?;
        exchange(&mut session, 22, 5, &[130])?;
        check_eq!(SensorId::ALL[2], SensorId::Water, "coolant metadata lane");
        let sequence = session.snapshot().metadata()[2].sequence;
        session.transport_fault(25).checked()?;
        check_eq!(session.poll(30), Err(SessionError::Client(TransactionError::WireFault)));
        check_eq!(session.snapshot().value_at(SensorId::Water, 30), None);
        check_eq!(
            session.change_epoch(1, 31),
            Err(SessionError::Client(TransactionError::Epoch))
        );
        session.change_epoch(2, 32).checked()?;
        let tx = session
            .poll(32)
            .checked()?
            .ok_or("fresh epoch requires capability discovery")?;
        check_eq!(tx.frame.data(), &[2, 1, 0, 0, 0, 0, 0, 0], "fresh epoch request");
        check_eq!(tx.frame.id(), 0x7E0, "configured route");
        check_eq!(session.tx_completed(tx.token, 33), Ok(None), "accept token once");
        check_eq!(
            session.tx_completed(tx.token, 34),
            Err(SessionError::Client(TransactionError::StaleTx))
        );
        check_eq!(
            session.receive(&reply(0, &0x0800_0000_u32.to_be_bytes())?, 1, 35),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(session.poll(35).checked()?, None); // old epoch didn't complete request
        check_eq!(
            session.receive(&reply(0, &0x0800_0000_u32.to_be_bytes())?, 2, 36),
            Ok(None),
            "no additional transmission"
        );
        begin(&mut session, 56, 5)?;
        check_eq!(
            session.receive(&reply(5, &[140])?, 2, 58),
            Ok(None),
            "no additional transmission"
        );
        let after = session.snapshot();
        check_eq!(after.value_at(SensorId::Water, 58), Some(100.0));
        check!(after.metadata()[2].sequence > sequence);
        check!(session.reset_statistics(1));
        check!(!session.reset_statistics(1));
        check_eq!(session.snapshot().reset_generation(), 1);
        Ok(())
    }

    /// Returns success if foreign replies, negative responses, clock reversal and missing TX completion
    /// preserve unavailable or fault status.
    ///
    /// # Errors
    /// An invalid source, negative response or clock fault produced a qualified reading.
    #[test]
    fn bad_source_negative_reply_clock_fault_and_tx_timeout_fail_closed() -> Result<(), String> {
        check_eq!(
            Session::new(0x700, 1).err(),
            Some(SessionError::Client(TransactionError::Address))
        );
        check_eq!(
            Session::new(0x7E8, 0).err(),
            Some(SessionError::Client(TransactionError::Epoch))
        );
        let mut session = Session::new(0x7E8, 1).checked()?;
        begin(&mut session, 0, 0)?;
        let other = CanFrame::new(0x7E9, reply(0, &0_u32.to_be_bytes())?.data()).checked()?;
        check_eq!(session.receive(&other, 1, 2), Ok(None), "no additional transmission");
        check_eq!(session.poll(3).checked()?, None);
        check_eq!(
            session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).checked()?, 1, 4),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(session.counters().negative, 1);
        check_eq!(session.snapshot().quality(SensorId::Water, 4), Quality::Unknown);
        check_eq!(session.poll(3), Err(SessionError::Client(TransactionError::Clock)));
        check_eq!(session.snapshot().quality(SensorId::Water, 4), Quality::TransportError);
        session.change_epoch(2, 5).checked()?;
        check!(
            matches!(session.poll(5), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
            "expected unsent capability request"
        ); // no UART completion
        check_eq!(
            session.poll(106),
            Err(SessionError::Client(TransactionError::WireFault))
        );
        check_eq!(session.snapshot().value_at(SensorId::Water, 106), None);
        Ok(())
    }

    /// Returns success if a regressed TX completion reports a transport clock fault and invalidates every
    /// previously valid sample.
    ///
    /// # Errors
    /// A backward completion time left previously measured channels valid.
    #[test]
    fn regressed_tx_completion_invalidates_every_previously_valid_sample() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        exchange(&mut session, 0, 0, &0x0800_0000_u32.to_be_bytes())?;
        exchange(&mut session, 22, 5, &[130])?;
        let tx = session.poll(1024).checked()?.checked()?;
        check_eq!(
            session.tx_completed(tx.token, 23),
            Err(SessionError::Client(TransactionError::Clock))
        );
        check_eq!(
            session.snapshot().quality(SensorId::Water, 1024),
            Quality::TransportError
        );
        check_eq!(session.snapshot().value_at(SensorId::Water, 1024), None);
        Ok(())
    }

    /// Returns success if twelve silent retries follow capped backoff without invented samples and a later
    /// valid fixture reply restores progress.
    ///
    /// # Errors
    /// Backoff departed from the expected retry sequence or created readings without a reply.
    #[test]
    fn sleeping_ecu_retries_are_bounded_and_never_invent_values() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        let mut now = 0;
        for failure in 1..=12_u32 {
            begin(&mut session, now, 0)?;
            now += 502;
            check_eq!(session.poll(now).checked()?, None);
            let delay = (250_u64 << (failure - 1).min(5)).max(1000);
            check_eq!(session.poll(now + delay - 1).checked()?, None);
            now += delay;
            for id in SensorId::ALL {
                check_eq!(session.snapshot().value_at(id, now), None);
            }
        }
        check_eq!(session.counters().timeouts, 12);
        exchange(&mut session, now, 0, &0x0800_0000_u32.to_be_bytes())?;
        exchange(&mut session, now + 22, 5, &[130])?;
        check_eq!(session.snapshot().value_at(SensorId::Water, now + 24), Some(90.0));
        Ok(())
    }

    /// Returns success if PID round-trip time starts at TX completion, includes pending delay and preserves
    /// accumulated statistics across epochs.
    ///
    /// # Errors
    /// A PID counter, deadline or latency bucket disagreed with the observed transmit and reply times.
    #[test]
    fn per_pid_timing_starts_at_actual_request_tx_and_preserves_epoch_totals() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        let tx = session.poll(10).checked()?.checked()?;
        check_eq!(session.channel(0).checked()?.requested, 1);
        check_eq!(session.channel(0).checked()?.transmitted, 0);
        check_eq!(
            session.tx_completed(tx.token, 20),
            Ok(None),
            "no additional transmission"
        );
        let pending = CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x78]).checked()?;
        check_eq!(session.receive(&pending, 1, 30), Ok(None), "no additional transmission");
        check_eq!(
            session.tx_completed(tx.token, 1),
            Err(SessionError::Client(TransactionError::StaleTx))
        );
        check_eq!(
            session.receive(&reply(0, &0x0800_0000_u32.to_be_bytes())?, 1, 50),
            Ok(None),
            "no additional transmission"
        );
        let stats = session.channel(0).checked()?;
        check_eq!((stats.requested, stats.transmitted, stats.completed), (1, 1, 1));
        check_eq!(
            (
                stats.replies,
                stats.last_reply_ms,
                stats.min_reply_ms,
                stats.max_reply_ms
            ),
            (1, Some(30), Some(30), Some(30))
        );
        check_eq!(session.channel(5).checked()?.requested, 0);
        check!(session.channel(0xFF).is_none());
        session.change_epoch(2, 51).checked()?;
        check_eq!(session.channel(0), Some(stats));
        let discovery = session.poll(51).checked()?.checked()?;
        check_eq!(
            session.tx_completed(discovery.token, 52),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&reply(0, &0x0800_0000_u32.to_be_bytes())?, 2, 54),
            Ok(None),
            "no additional transmission"
        );
        let measurement = session.poll(74).checked()?.checked()?;
        check_eq!(
            session.tx_completed(measurement.token, 75),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&pending, 2, 100),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&reply(5, &[130])?, 2, 600),
            Ok(None),
            "no additional transmission"
        ); // beyond initial500ms, within NRC78
        let telemetry = session.telemetry();
        let water = telemetry.channels.iter().find(|channel| channel.pid == 5).checked()?;
        check_eq!(
            (
                water.counters.requested,
                water.counters.completed,
                water.counters.replies
            ),
            (1, 1, 1)
        );
        check_eq!(water.counters.last_reply_ms, Some(525));
        check_eq!(water.reply_ms.max, Some(525));
        let bounds = water.reply_ms.p99.checked()?;
        check!(bounds.lower <= 525 && bounds.upper >= 525);
        check_eq!(
            session.counters().completed,
            telemetry
                .channels
                .iter()
                .map(|channel| channel.counters.completed)
                .sum::<u32>()
        );
        check_eq!(telemetry.channels[0].reply_ms.samples, 2);
        Ok(())
    }

    /// Returns success if unsent requests acquire no reply latency and duplicate or stale events cannot
    /// double-count terminal outcomes.
    ///
    /// # Errors
    /// A stale completion changed a failure count or created a reply latency.
    #[test]
    fn per_pid_failures_do_not_invent_rtt_or_double_count_stale_events() -> Result<(), String> {
        let mut session = Session::new(0x7E8, 1).checked()?;
        check!(
            matches!(session.poll(0), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
            "expected unsent capability request"
        ); // request never reaches the wire
        check!(session.tick(101).is_err());
        let stats = session.channel(0).checked()?;
        check_eq!(
            (stats.timeouts, stats.transmitted, stats.replies, stats.abandoned),
            (1, 0, 0, 0)
        );
        check_eq!(stats.last_reply_ms, None);
        session.change_epoch(2, 102).checked()?;
        let tx = session.poll(102).checked()?.checked()?;
        check_eq!(
            session.tx_completed(tx.token, 103),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).checked()?, 2, 108),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).checked()?, 2, 109),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            (
                session.channel(0).checked()?.negative,
                session.channel(0).checked()?.replies
            ),
            (1, 1)
        );
        let retry = session.poll(1108).checked()?.checked()?;
        check_eq!(
            session.tx_completed(retry.token, 1109),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            session.receive(&reply(0, &[0])?, 2, 1110),
            Ok(None),
            "no additional transmission"
        );
        check_eq!(
            (
                session.channel(0).checked()?.malformed,
                session.channel(0).checked()?.replies
            ),
            (1, 1)
        );
        check!(
            matches!(session.poll(2110), Ok(Some(deferred)) if deferred.frame.id() == 0x7E0 && deferred.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
            "expected unsent capability request"
        );
        session.transport_fault(2111).checked()?;
        session.transport_fault(2112).checked()?;
        let interrupted = session.channel(0).checked()?;
        check_eq!(
            (
                interrupted.abandoned,
                interrupted.transport_faults,
                interrupted.requested
            ),
            (1, 1, 4)
        );
        session.change_epoch(3, 2113).checked()?;
        check!(
            matches!(session.poll(2113), Ok(Some(deferred)) if deferred.frame.id() == 0x7E0 && deferred.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
            "expected unsent capability request"
        );
        session.change_epoch(4, 2114).checked()?;
        check_eq!(session.channel(0).checked()?.abandoned, 2);
        check!(
            matches!(session.poll(2114), Ok(Some(deferred)) if deferred.frame.id() == 0x7E0 && deferred.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
            "expected unsent capability request"
        );
        check!(session.tick(2113).is_err());
        check_eq!(session.channel(0).checked()?.transport_faults, 2);
        check_eq!(session.channel(0).checked()?.abandoned, 3);
        Ok(())
    }

    /// Returns success if session and telemetry storage stay bounded and every scheduled PID starts with an
    /// empty, unavailable timing distribution.
    ///
    /// # Errors
    /// Session storage exceeded its bound or a PID had nonempty timing data before polling.
    #[test]
    fn telemetry_storage_is_bounded_and_covers_all_scheduler_slots() -> Result<(), String> {
        use dashboard_host_validation::diagnostics::session::{PIDS, Telemetry};
        let session_overhead = size_of::<Session<'_>>() - size_of::<AcquisitionModel<&ValidatedConfig>>();
        check!(session_overhead < 8 * 1024, "session overhead: {session_overhead}");
        check!(size_of::<Telemetry>() < 2 * 1024);
        let session = Session::new(0x7E8, 1).checked()?;
        let snapshot = session.telemetry();
        for (index, channel) in snapshot.channels.iter().enumerate() {
            check_eq!(channel.pid, *PIDS.get(index).checked()?);
            check_eq!(channel.reply_ms.samples, 0);
            check!(channel.reply_ms.p99.is_none());
        }
        Ok(())
    }
}
