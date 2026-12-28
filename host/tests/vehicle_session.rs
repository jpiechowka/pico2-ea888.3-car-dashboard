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

use dashboard_config::ValidatedConfig;
use dashboard_host_validation::acquisition::AcquisitionModel;
use dashboard_host_validation::diagnostics::CanFrame;
use dashboard_host_validation::diagnostics::client::TransactionError;
use dashboard_host_validation::diagnostics::session::{Session, SessionError};
use dashboard_host_validation::samples::{Quality, SensorId};

/// Returns a standard 0x7E8 single-frame positive `pid` reply containing `bytes`; panics when more than five bytes are
/// supplied.
fn reply(
    pid: u8,
    bytes: &[u8],
) -> CanFrame {
    let mut data = [0; 8];
    data[0] = bytes.len() as u8 + 2;
    data[1] = 0x41;
    data[2] = pid;
    data[3..3 + bytes.len()].copy_from_slice(bytes);
    CanFrame::new(0x7E8, &data).unwrap()
}
/// Polls `session` at `at` milliseconds, requires due OBD `pid`, and completes its TX one millisecond later.
/// Panics on unexpected scheduling/protocol state or fixture clock overflow.
fn begin(
    session: &mut Session<'_>,
    at: u64,
    pid: u8,
) {
    let tx = session.poll(at).unwrap().expect("request due");
    assert_eq!(&tx.frame.data()[..3], &[2, 1, pid]);
    assert_eq!(tx.frame.id(), 0x7E0);
    assert_eq!(
        session.tx_completed(tx.token, at + 1),
        Ok(None),
        "no additional transmission"
    );
}
/// Runs due `pid` request in `session` at `at` milliseconds and injects `bytes` in an epoch 1 reply two milliseconds
/// later. Panics on scheduling, decoder or protocol mismatch; sends no physical traffic.
fn exchange(
    session: &mut Session<'_>,
    at: u64,
    pid: u8,
    bytes: &[u8],
) {
    begin(session, at, pid);
    assert_eq!(session.receive(&reply(pid, bytes), 1, at + 2).unwrap(), None);
}
/// Admits three capability pages into `session` at 0/22/44ms, advertising coolant, intake, voltage and oil PIDs.
/// Panics if the synthetic scheduler exchange differs.
fn discover(session: &mut Session<'_>) {
    exchange(session, 0, 0, &0x0802_0001u32.to_be_bytes()); // 05, 0F, 20
    exchange(session, 22, 0x20, &1u32.to_be_bytes()); // 40
    exchange(session, 44, 0x40, &0x4000_0010u32.to_be_bytes()); // 42, 5C
}

/// Capability discovery precedes fair supported polling; exact decoded values preserve unavailable proprietary
/// channels.
#[test]
fn discovery_precedes_fair_supported_queries_and_samples_keep_sources() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    assert_eq!(session.snapshot().quality(SensorId::Water, 0), Quality::Unknown);
    discover(&mut session);
    exchange(&mut session, 66, 5, &[135]);
    exchange(&mut session, 88, 0x0F, &[70]);
    exchange(&mut session, 110, 0x42, &[0x36, 0xB0]);
    exchange(&mut session, 132, 0x5C, &[140]);
    let snapshot = session.snapshot();
    for (id, value) in [
        (SensorId::Water, 95.0),
        (SensorId::Iat, 30.0),
        (SensorId::Oil, 100.0),
        (SensorId::Battery, 14.0),
    ] {
        assert_eq!(snapshot.value_at(id, 134), Some(value));
    }
    for id in [SensorId::Boost, SensorId::Dsg, SensorId::Egt, SensorId::Lambda] {
        assert_eq!(snapshot.value_at(id, 134), None);
        assert_eq!(snapshot.quality(id, 134), Quality::Unknown);
    }
    assert_eq!(session.poll(611).unwrap(), None);
    begin(&mut session, 612, 0x42);
    assert_eq!(session.poll(613).unwrap(), None); // one outstanding
    assert_eq!(session.counters().completed, 7);
}

/// Missing capability continuation proves only the affected generic channels unsupported; valid zero coolant remains
/// data.
#[test]
fn absent_continuation_marks_only_proven_unsupported_channels() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    exchange(&mut session, 0, 0, &0x0800_0000u32.to_be_bytes()); // coolant only
    let snapshot = session.snapshot();
    for id in [SensorId::Iat, SensorId::Oil, SensorId::Battery] {
        assert_eq!(snapshot.quality(id, 2), Quality::Unsupported);
    }
    assert_eq!(snapshot.quality(SensorId::Water, 2), Quality::Unknown);
    exchange(&mut session, 22, 5, &[40]);
    assert_eq!(session.snapshot().value_at(SensorId::Water, 24), Some(0.0));
    for now in 25..1024 {
        assert_eq!(session.poll(now).unwrap(), None);
    }
    begin(&mut session, 1024, 5);
}

/// Failed capability discovery leaves unproven support Unknown and gives already-advertised channels a turn before
/// retry.
#[test]
fn failed_capability_page_does_not_starve_known_channels_or_claim_unsupported() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    exchange(&mut session, 0, 0, &0x0800_0001u32.to_be_bytes());
    begin(&mut session, 22, 0x20);
    assert_eq!(session.poll(524).unwrap(), None); // first-response timeout
    assert_eq!(session.snapshot().quality(SensorId::Oil, 524), Quality::Unknown);
    assert_eq!(session.poll(1523).unwrap(), None); // bounded quiet interval
    // A failed page cannot starve channels already advertised on earlier pages.
    exchange(&mut session, 1524, 5, &[130]);
    exchange(&mut session, 1546, 0x20, &0u32.to_be_bytes());
    assert_eq!(session.snapshot().value_at(SensorId::Water, 1548), Some(90.0));
    assert_eq!(session.counters().timeouts, 1);
}

/// Timeout and wrong-width payload revoke live quality/history while retaining last-good raw statistics until recovery.
#[test]
fn timeout_and_malformed_refresh_invalidate_without_corrupting_last_good_statistics() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    exchange(&mut session, 0, 0, &0x0800_0000u32.to_be_bytes());
    exchange(&mut session, 22, 5, &[130]);
    let before = session.snapshot();
    begin(&mut session, 1024, 5);
    assert_eq!(session.poll(1526), Ok(None), "expired response enters backoff");
    let failed = session.snapshot();
    assert_eq!(failed.value_at(SensorId::Water, 1526), None);
    assert_eq!(failed.quality(SensorId::Water, 1526), Quality::TransportError);
    let old = before.sensor(SensorId::Water);
    let water = failed.sensor(SensorId::Water);
    assert_eq!(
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
    assert_eq!(water.history().bounds(), None, "fault invalidates connectivity");
    begin(&mut session, 2526, 5);
    assert_eq!(
        session.receive(&reply(5, &[140, 0]), 1, 2528),
        Ok(None),
        "no additional transmission"
    ); // bad decoder width
    assert_eq!(
        session.snapshot().quality(SensorId::Water, 2528),
        Quality::InvalidPayload
    );
    let snapshot = session.snapshot();
    let malformed = snapshot.sensor(SensorId::Water);
    assert_eq!(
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
    assert_eq!(malformed.history().bounds(), None);
    exchange(&mut session, 3528, 5, &[140]);
    assert_eq!(session.snapshot().value_at(SensorId::Water, 3530), Some(100.0));
    assert_eq!(session.counters().malformed, 1);
}

/// Wire faults block polling until a newer epoch; old replies/completions cannot revive samples or repeat reset
/// acknowledgment.
#[test]
fn known_wire_loss_blocks_queries_until_a_new_epoch_and_late_replies_cannot_restore_data() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    exchange(&mut session, 0, 0, &0x0800_0000u32.to_be_bytes());
    exchange(&mut session, 22, 5, &[130]);
    let sequence = session.snapshot().metadata()[SensorId::Water as usize].sequence;
    session.transport_fault(25).unwrap();
    assert_eq!(session.poll(30), Err(SessionError::Client(TransactionError::WireFault)));
    assert_eq!(session.snapshot().value_at(SensorId::Water, 30), None);
    assert_eq!(
        session.change_epoch(1, 31),
        Err(SessionError::Client(TransactionError::Epoch))
    );
    session.change_epoch(2, 32).unwrap();
    let tx = session
        .poll(32)
        .unwrap()
        .expect("fresh epoch requires capability discovery");
    assert_eq!(tx.frame.data(), &[2, 1, 0, 0, 0, 0, 0, 0], "fresh epoch request");
    assert_eq!(tx.frame.id(), 0x7E0, "configured route");
    assert_eq!(session.tx_completed(tx.token, 33), Ok(None), "accept token once");
    assert_eq!(
        session.tx_completed(tx.token, 34),
        Err(SessionError::Client(TransactionError::StaleTx))
    );
    assert_eq!(
        session.receive(&reply(0, &0x0800_0000u32.to_be_bytes()), 1, 35),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(session.poll(35).unwrap(), None); // old epoch didn't complete request
    assert_eq!(
        session.receive(&reply(0, &0x0800_0000u32.to_be_bytes()), 2, 36),
        Ok(None),
        "no additional transmission"
    );
    begin(&mut session, 56, 5);
    assert_eq!(
        session.receive(&reply(5, &[140]), 2, 58),
        Ok(None),
        "no additional transmission"
    );
    let after = session.snapshot();
    assert_eq!(after.value_at(SensorId::Water, 58), Some(100.0));
    assert!(after.metadata()[SensorId::Water as usize].sequence > sequence);
    assert!(session.reset_statistics(1));
    assert!(!session.reset_statistics(1));
    assert_eq!(session.snapshot().reset_generation(), 1);
}

/// Foreign ECU replies, negative responses, clock reversal and missing TX completion preserve explicit
/// unavailable/fault state.
#[test]
fn bad_source_negative_reply_clock_fault_and_tx_timeout_fail_closed() {
    assert!(Session::new(0x700, 1).is_err());
    assert!(Session::new(0x7E8, 0).is_err());
    let mut session = Session::new(0x7E8, 1).unwrap();
    begin(&mut session, 0, 0);
    let other = CanFrame::new(0x7E9, reply(0, &0u32.to_be_bytes()).data()).unwrap();
    assert_eq!(session.receive(&other, 1, 2), Ok(None), "no additional transmission");
    assert_eq!(session.poll(3).unwrap(), None);
    assert_eq!(
        session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).unwrap(), 1, 4),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(session.counters().negative, 1);
    assert_eq!(session.snapshot().quality(SensorId::Water, 4), Quality::Unknown);
    assert_eq!(session.poll(3), Err(SessionError::Client(TransactionError::Clock)));
    assert_eq!(session.snapshot().quality(SensorId::Water, 4), Quality::TransportError);
    session.change_epoch(2, 5).unwrap();
    assert!(
        matches!(session.poll(5), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
        "expected unsent capability request"
    ); // no UART completion
    assert_eq!(
        session.poll(106),
        Err(SessionError::Client(TransactionError::WireFault))
    );
    assert_eq!(session.snapshot().value_at(SensorId::Water, 106), None);
}

/// A regressed current TX completion invalidates previously valid samples as a transport clock fault.
#[test]
fn regressed_tx_completion_invalidates_every_previously_valid_sample() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    exchange(&mut session, 0, 0, &0x0800_0000u32.to_be_bytes());
    exchange(&mut session, 22, 5, &[130]);
    let tx = session.poll(1024).unwrap().unwrap();
    assert_eq!(
        session.tx_completed(tx.token, 23),
        Err(SessionError::Client(TransactionError::Clock))
    );
    assert_eq!(
        session.snapshot().quality(SensorId::Water, 1024),
        Quality::TransportError
    );
    assert_eq!(session.snapshot().value_at(SensorId::Water, 1024), None);
}

/// Twelve silent-ECU retries follow capped backoff without invented values and allow recovery on a later real fixture
/// reply.
#[test]
fn sleeping_ecu_retries_are_bounded_and_never_invent_values() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    let mut now = 0;
    for failure in 1..=12u32 {
        begin(&mut session, now, 0);
        now += 502;
        assert_eq!(session.poll(now).unwrap(), None);
        let delay = (250u64 << (failure - 1).min(5)).max(1000);
        assert_eq!(session.poll(now + delay - 1).unwrap(), None);
        now += delay;
        for id in SensorId::ALL {
            assert_eq!(session.snapshot().value_at(id, now), None);
        }
    }
    assert_eq!(session.counters().timeouts, 12);
    exchange(&mut session, now, 0, &0x0800_0000u32.to_be_bytes());
    exchange(&mut session, now + 22, 5, &[130]);
    assert_eq!(session.snapshot().value_at(SensorId::Water, now + 24), Some(90.0));
}

/// PID RTT starts at actual TX completion, includes response-pending delay and preserves accumulated statistics across
/// epochs.
#[test]
fn per_pid_timing_starts_at_actual_request_tx_and_preserves_epoch_totals() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    let tx = session.poll(10).unwrap().unwrap();
    assert_eq!(session.channel(0).unwrap().requested, 1);
    assert_eq!(session.channel(0).unwrap().transmitted, 0);
    assert_eq!(
        session.tx_completed(tx.token, 20),
        Ok(None),
        "no additional transmission"
    );
    let pending = CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x78]).unwrap();
    assert_eq!(session.receive(&pending, 1, 30), Ok(None), "no additional transmission");
    assert!(session.tx_completed(tx.token, 1).is_err());
    assert_eq!(
        session.receive(&reply(0, &0x0800_0000u32.to_be_bytes()), 1, 50),
        Ok(None),
        "no additional transmission"
    );
    let stats = session.channel(0).unwrap();
    assert_eq!((stats.requested, stats.transmitted, stats.completed), (1, 1, 1));
    assert_eq!(
        (
            stats.replies,
            stats.last_reply_ms,
            stats.min_reply_ms,
            stats.max_reply_ms
        ),
        (1, Some(30), Some(30), Some(30))
    );
    assert_eq!(session.channel(5).unwrap().requested, 0);
    assert!(session.channel(0xFF).is_none());
    session.change_epoch(2, 51).unwrap();
    assert_eq!(session.channel(0), Some(stats));
    let tx = session.poll(51).unwrap().unwrap();
    assert_eq!(
        session.tx_completed(tx.token, 52),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&reply(0, &0x0800_0000u32.to_be_bytes()), 2, 54),
        Ok(None),
        "no additional transmission"
    );
    let tx = session.poll(74).unwrap().unwrap();
    assert_eq!(
        session.tx_completed(tx.token, 75),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&pending, 2, 100),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&reply(5, &[130]), 2, 600),
        Ok(None),
        "no additional transmission"
    ); // beyond initial500ms, within NRC78
    let telemetry = session.telemetry();
    let water = telemetry.channels.iter().find(|c| c.pid == 5).unwrap();
    assert_eq!(
        (
            water.counters.requested,
            water.counters.completed,
            water.counters.replies
        ),
        (1, 1, 1)
    );
    assert_eq!(water.counters.last_reply_ms, Some(525));
    assert_eq!(water.reply_ms.max, Some(525));
    let bounds = water.reply_ms.p99.unwrap();
    assert!(bounds.lower <= 525 && bounds.upper >= 525);
    assert_eq!(
        session.counters().completed,
        telemetry.channels.iter().map(|c| c.counters.completed).sum::<u32>()
    );
    assert_eq!(telemetry.channels[0].reply_ms.samples, 2);
}

/// Untransmitted timeouts have no RTT; duplicate/stale faults and replies cannot double-count terminal PID outcomes.
#[test]
fn per_pid_failures_do_not_invent_rtt_or_double_count_stale_events() {
    let mut session = Session::new(0x7E8, 1).unwrap();
    assert!(
        matches!(session.poll(0), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
        "expected unsent capability request"
    ); // request never reaches the wire
    assert!(session.tick(101).is_err());
    let stats = session.channel(0).unwrap();
    assert_eq!(
        (stats.timeouts, stats.transmitted, stats.replies, stats.abandoned),
        (1, 0, 0, 0)
    );
    assert_eq!(stats.last_reply_ms, None);
    session.change_epoch(2, 102).unwrap();
    let tx = session.poll(102).unwrap().unwrap();
    assert_eq!(
        session.tx_completed(tx.token, 103),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).unwrap(), 2, 108),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&CanFrame::new(0x7E8, &[3, 0x7F, 1, 0x12]).unwrap(), 2, 109),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        (
            session.channel(0).unwrap().negative,
            session.channel(0).unwrap().replies
        ),
        (1, 1)
    );
    let tx = session.poll(1108).unwrap().unwrap();
    assert_eq!(
        session.tx_completed(tx.token, 1109),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        session.receive(&reply(0, &[0]), 2, 1110),
        Ok(None),
        "no additional transmission"
    );
    assert_eq!(
        (
            session.channel(0).unwrap().malformed,
            session.channel(0).unwrap().replies
        ),
        (1, 1)
    );
    assert!(
        matches!(session.poll(2110), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
        "expected unsent capability request"
    );
    session.transport_fault(2111).unwrap();
    session.transport_fault(2112).unwrap();
    let stats = session.channel(0).unwrap();
    assert_eq!((stats.abandoned, stats.transport_faults, stats.requested), (1, 1, 4));
    session.change_epoch(3, 2113).unwrap();
    assert!(
        matches!(session.poll(2113), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
        "expected unsent capability request"
    );
    session.change_epoch(4, 2114).unwrap();
    assert_eq!(session.channel(0).unwrap().abandoned, 2);
    assert!(
        matches!(session.poll(2114), Ok(Some(tx)) if tx.frame.id() == 0x7E0 && tx.frame.data() == [2, 1, 0, 0, 0, 0, 0, 0]),
        "expected unsent capability request"
    );
    assert!(session.tick(2113).is_err());
    assert_eq!(session.channel(0).unwrap().transport_faults, 2);
    assert_eq!(session.channel(0).unwrap().abandoned, 3);
}

/// Session/telemetry storage remains bounded and every scheduler PID starts with an unavailable, empty timing
/// distribution.
#[test]
fn telemetry_storage_is_bounded_and_covers_all_scheduler_slots() {
    use dashboard_host_validation::diagnostics::session::{PIDS, Telemetry};
    let session_overhead = size_of::<Session<'_>>() - size_of::<AcquisitionModel<&ValidatedConfig>>();
    assert!(session_overhead < 8 * 1024, "session overhead: {session_overhead}");
    assert!(size_of::<Telemetry>() < 2 * 1024);
    let session = Session::new(0x7E8, 1).unwrap();
    let snapshot = session.telemetry();
    for (index, channel) in snapshot.channels.iter().enumerate() {
        assert_eq!(channel.pid, PIDS[index]);
        assert_eq!(channel.reply_ms.samples, 0);
        assert!(channel.reply_ms.p99.is_none());
    }
}
