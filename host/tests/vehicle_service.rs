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
//! Scripted UART boundary tests for historical Longan service ownership, qualification, drains and recovery.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use dashboard_host_validation::diagnostics::service::{IoError, LinkState, Port, Profile, ReceiveContract, Vehicle};
use dashboard_host_validation::samples::{Quality, SensorId};

/// Shared simulated UART state; models poll boundaries and faults, not electrical timing.
struct Registers {
    /// Bytes awaiting software read in arrival order.
    rx: VecDeque<u8>,
    /// Accepted transmit bytes since the last test drain.
    sent: Vec<u8>,
    /// Write polls, including zero-progress calls.
    writes: usize,
    /// Read polls, including pending/error calls.
    reads: usize,
    /// RX-discard attempts, including failures.
    discards: usize,
    /// Maximum accepted bytes per write poll; zero injects invalid progress.
    limit: usize,
    /// Simulated UART wire-busy state, independent of flush readiness.
    busy: bool,
    /// Whether flush returns immediately rather than pending.
    flush_ready: bool,
    /// Fail discard before clearing buffered data or sticky errors.
    discard_fails: bool,
    /// Sticky receive fault sampled independently before/after copies.
    rx_error: Option<IoError>,
    /// Latch Overrun immediately after copying a read prefix.
    fault_after_copy: bool,
    /// Return an impossible length after copying to exercise invalid-port quarantine.
    invalid_read_count: bool,
}
impl Default for Registers {
    /// Returns empty queues/counters, 24-byte writes and idle/flushed fault-free transport.
    fn default() -> Self {
        Self {
            rx: VecDeque::new(),
            sent: Vec::new(),
            writes: 0,
            reads: 0,
            discards: 0,
            limit: 24,
            busy: false,
            flush_ready: true,
            discard_fails: false,
            rx_error: None,
            fault_after_copy: false,
            invalid_read_count: false,
        }
    }
}
/// Cloneable handle sharing one single-threaded UART model with owner and test driver.
#[derive(Clone, Default)]
struct Hardware(
    /// Shared register state; overlapping RefCell borrows panic.
    Rc<RefCell<Registers>>,
);
impl Hardware {
    /// Appends `bytes` to simulated RX without waking a task; tests explicitly drive the next step.
    fn feed(
        &self,
        bytes: &[u8],
    ) {
        self.0.borrow_mut().rx.extend(bytes);
    }

    /// Returns all accepted TX bytes and clears capture without changing TX counters/readiness.
    fn take_tx(&self) -> Vec<u8> { std::mem::take(&mut self.0.borrow_mut().sent) }
}
impl Port for Hardware {
    /// Copies queued data into `bytes`, counting reads; returns Pending when empty or a sticky error before copying.
    /// Injection may latch a fault after copying or return an impossible length; no waker is registered.
    fn poll_read(
        &mut self,
        _: &mut Context<'_>,
        bytes: &mut [u8],
    ) -> Poll<Result<usize, IoError>> {
        let mut r = self.0.borrow_mut();
        r.reads += 1;
        if let Some(error) = r.rx_error {
            return Poll::Ready(Err(error));
        }
        if r.rx.is_empty() {
            return Poll::Pending;
        }
        let n = bytes.len().min(r.rx.len());
        for byte in &mut bytes[..n] {
            *byte = r.rx.pop_front().unwrap();
        }
        if r.fault_after_copy {
            r.rx_error = Some(IoError::Overrun);
        }
        Poll::Ready(Ok(if r.invalid_read_count { bytes.len() + 1 } else { n }))
    }

    /// Appends at most the configured limit from `bytes`; returns Ready with accepted length, including injected zero
    /// progress.
    fn poll_write(
        &mut self,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<Result<usize, IoError>> {
        let mut r = self.0.borrow_mut();
        r.writes += 1;
        let n = bytes.len().min(r.limit);
        r.sent.extend_from_slice(&bytes[..n]);
        Poll::Ready(Ok(n))
    }

    /// Returns Ready success when the flush flag is set; otherwise Pending without registering a waker.
    fn poll_flush(
        &mut self,
        _: &mut Context<'_>,
    ) -> Poll<Result<(), IoError>> {
        if self.0.borrow().flush_ready {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }

    /// Returns simulated wire-busy independently of accepted bytes and flush completion.
    fn busy(&self) -> bool { self.0.borrow().busy }

    /// Returns the current sticky receive fault without clearing it.
    fn rx_error(&self) -> Option<IoError> { self.0.borrow().rx_error }

    /// Counts the attempt and returns injected Overrun unchanged, or clears RX/error state and returns success.
    fn discard_rx(&mut self) -> Result<(), IoError> {
        let mut r = self.0.borrow_mut();
        r.discards += 1;
        if r.discard_fails {
            return Err(IoError::Overrun);
        }
        r.rx.clear();
        r.rx_error = None;
        Ok(())
    }
}
/// Returns a 0x7E8 owner with receive `contract` and shared fake hardware at 0ms; invalid profile panics.
fn new(contract: ReceiveContract) -> (Vehicle<'static, Hardware>, Hardware) {
    let hardware = Hardware::default();
    let vehicle = Vehicle::new(
        hardware.clone(),
        Profile {
            responder: 0x7E8,
            receive: contract,
        },
        0,
    )
    .unwrap();
    (vehicle, hardware)
}
/// Drives one bounded `vehicle` step at `now` milliseconds with a noop waker.
fn tick(
    vehicle: &mut Vehicle<'_, Hardware>,
    now: u64,
) {
    vehicle.step(&mut Context::from_waker(Waker::noop()), now);
}
/// Returns the 12-byte RX record: big-endian 32-bit `id` then eight `data` bytes; no ID validation.
fn record(
    id: u16,
    data: [u8; 8],
) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[..4].copy_from_slice(&u32::from(id).to_be_bytes());
    bytes[4..].copy_from_slice(&data);
    bytes
}
/// Drives `vehicle`/`hw` through exact setting-mode/AT exchanges relative to `base` milliseconds, stopping after AT+Q
/// TX. Panics on unexpected command bytes or fixture clock overflow.
fn handshake_until_exit(
    vehicle: &mut Vehicle<'_, Hardware>,
    hw: &Hardware,
    base: u64,
) {
    tick(vehicle, base);
    tick(vehicle, base + 50);
    tick(vehicle, base + 51);
    assert_eq!(hw.take_tx(), b"+++");
    hw.feed(b"ENTER INTO SETTING MODE\r\n");
    tick(vehicle, base + 52);
    tick(vehicle, base + 53);
    assert_eq!(hw.take_tx(), b"AT\r\n");
    hw.feed(b"OK\r\n");
    tick(vehicle, base + 54);
    tick(vehicle, base + 55);
    assert_eq!(hw.take_tx(), b"AT+Q\r\n");
}
/// Completes `vehicle`/`hw` bootstrap from `base` milliseconds, then separately observes drained RX at a record
/// boundary. Uses exact banners and panics on command/clock fixture mismatch.
fn handshake(
    vehicle: &mut Vehicle<'_, Hardware>,
    hw: &Hardware,
    base: u64,
) {
    handshake_until_exit(vehicle, hw, base);
    hw.feed(b"OK\r\nENTER DATA MODE\r\n");
    tick(vehicle, base + 56);
    tick(vehicle, base + 56); // separate pass observes drained RX at a boundary
}
/// Bootstraps `vehicle`/`hw` at 0ms, advertises coolant support and advances to its due request at 78ms.
/// Panics unless capability query bytes match the standard OBD fixture transaction.
fn coolant_request(
    vehicle: &mut Vehicle<'_, Hardware>,
    hw: &Hardware,
) {
    handshake(vehicle, hw, 0);
    tick(vehicle, 57);
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
    hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
    tick(vehicle, 58);
    tick(vehicle, 78);
}

/// Unqualified bootstrap retains raw records but never issues diagnostic requests or publishes decoded values.
#[test]
fn unqualified_profile_records_raw_data_but_never_polls_can_or_publishes_values() {
    let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
    handshake(&mut vehicle, &hw, 0);
    assert_eq!(vehicle.link().state, LinkState::Unqualified);
    for (i, data) in [[6, 0x41, 0, 8, 0, 0, 0, 0], [3, 0x41, 5, 135, 0, 0, 0, 0]]
        .iter()
        .enumerate()
    {
        hw.feed(&record(0x7E8, *data));
        tick(&mut vehicle, 100 + i as u64);
    }
    tick(&mut vehicle, 30_000);
    assert!(hw.take_tx().is_empty());
    assert_eq!(vehicle.link().raw_records, 2);
    assert_eq!(vehicle.snapshot().quality(SensorId::Water, 30_000), Quality::Unknown);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 30_000), None);
}

/// Recovery/maintenance retain the exact configuration reference and 100ms freshness policy across new epochs.
#[test]
fn configured_owner_preserves_selection_and_freshness_through_recovery_and_maintenance() {
    use dashboard_host_validation::view_config::{Channel, default_config, validate};
    let mut config = default_config();
    config.sources[Channel::Water.index()].freshness_ms = 100;
    let config = validate(config).unwrap();
    let hw = Hardware::default();
    let mut vehicle = Vehicle::configured(
        hw.clone(),
        Profile {
            responder: 0x7E8,
            receive: ReceiveContract::PaddedStandardDataDlc8,
        },
        0,
        &config,
    )
    .unwrap();
    for (cycle, base) in [0, 1330, 2330].into_iter().enumerate() {
        handshake(&mut vehicle, &hw, base);
        tick(&mut vehicle, base + 57);
        assert_eq!(hw.take_tx()[8], 0);
        hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
        tick(&mut vehicle, base + 58);
        tick(&mut vehicle, base + 78);
        tick(&mut vehicle, base + 79);
        assert_eq!(hw.take_tx()[8], 5);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        tick(&mut vehicle, base + 80);
        assert_eq!(vehicle.snapshot().value_at(SensorId::Water, base + 180), Some(95.0));
        assert_eq!(vehicle.snapshot().quality(SensorId::Water, base + 181), Quality::Stale);
        assert!(core::ptr::eq(vehicle.configuration().unwrap(), &config));
        assert!(vehicle.reset_statistics(cycle as u64 + 1));
        assert!(core::ptr::eq(vehicle.configuration().unwrap(), &config));
        if cycle == 0 {
            hw.0.borrow_mut().rx_error = Some(IoError::Overrun);
            tick(&mut vehicle, 1080);
            assert_eq!(vehicle.link().state, LinkState::Recovering);
        } else if cycle == 1 {
            vehicle.request_pause(1500).unwrap();
            tick(&mut vehicle, 1500);
            assert!(vehicle.paused());
            vehicle.resume(2330).unwrap();
        }
        if cycle < 2 {
            assert_eq!(vehicle.snapshot().value_at(SensorId::Water, base + 181), None);
        }
    }
}

/// Valid/fallback settings cannot promote an unqualified transport, including after maintenance restart.
#[test]
fn runtime_fallback_or_enabled_sources_never_qualify_a_transport() {
    use dashboard_host_validation::view_config::{default_config, load_at_boot, validate};
    for config in [validate(default_config()).unwrap(), load_at_boot(b"bad config").config] {
        let hw = Hardware::default();
        let mut vehicle = Vehicle::configured(hw.clone(), Profile::UNQUALIFIED, 0, &config).unwrap();
        handshake(&mut vehicle, &hw, 0);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        tick(&mut vehicle, 100);
        tick(&mut vehicle, 10_000);
        assert!(hw.take_tx().is_empty());
        assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 100), None);
        vehicle.request_pause(10_000).unwrap();
        tick(&mut vehicle, 10_000);
        vehicle.resume(11_000).unwrap();
        handshake(&mut vehicle, &hw, 11_000);
        assert_eq!(vehicle.link().state, LinkState::Unqualified);
        assert!(core::ptr::eq(vehicle.configuration().unwrap(), &config));
        assert!(hw.take_tx().is_empty());
    }
}

/// Maintenance drains TX bytes, flush and wire-busy before parking, leaves RX unread and restarts with fresh discovery.
#[test]
fn maintenance_drains_every_byte_then_flush_and_busy_without_consuming_replies() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    coolant_request(&mut vehicle, &hw);
    hw.0.borrow_mut().limit = 1;
    hw.0.borrow_mut().flush_ready = false;
    tick(&mut vehicle, 79); // Only four of fourteen bytes have reached the UART.
    assert_eq!(hw.0.borrow().sent.len(), 4);
    vehicle.request_pause(79).unwrap();
    assert!(!vehicle.paused());
    assert!(vehicle.request_pause(80).is_err()); // cannot renew the drain deadline
    hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
    for now in 80..85 {
        tick(&mut vehicle, now);
    }
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
    assert!(!vehicle.paused());
    assert_eq!(hw.0.borrow().rx.len(), 12);
    hw.0.borrow_mut().flush_ready = true;
    hw.0.borrow_mut().busy = true;
    tick(&mut vehicle, 85);
    assert!(!vehicle.paused());
    hw.0.borrow_mut().busy = false;
    tick(&mut vehicle, 86);
    assert!(vehicle.paused());
    assert_eq!(vehicle.link().state, LinkState::Maintenance);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 86), None);
    let reads = hw.0.borrow().reads;
    for now in 87..1000 {
        tick(&mut vehicle, now);
    }
    assert_eq!(hw.0.borrow().reads, reads);
    assert!(hw.take_tx().is_empty());
    vehicle.resume(1000).unwrap();
    assert!(!vehicle.paused());
    assert!(vehicle.resume(1000).is_err());
    hw.0.borrow_mut().limit = 24;
    handshake(&mut vehicle, &hw, 1000);
    tick(&mut vehicle, 1057);
    // Fresh epoch discovers capabilities, never reuses the old coolant reply.
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 1057), None);
}

/// Unqualified/bootstrap owners park only after flush/wire idle; parked faults are discarded by fresh bootstrap.
#[test]
fn maintenance_can_pause_unqualified_or_recovering_owners_without_polling() {
    for online in [false, true] {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
        if online {
            handshake(&mut vehicle, &hw, 0);
        }
        vehicle.request_pause(60).unwrap();
        hw.0.borrow_mut().flush_ready = false;
        tick(&mut vehicle, 60);
        assert!(!vehicle.paused());
        hw.0.borrow_mut().flush_ready = true;
        hw.0.borrow_mut().busy = true;
        tick(&mut vehicle, 61);
        assert!(!vehicle.paused());
        hw.0.borrow_mut().busy = false;
        tick(&mut vehicle, 62);
        assert!(vehicle.paused());
        hw.0.borrow_mut().rx_error = Some(IoError::Overrun);
        tick(&mut vehicle, 100);
        assert!(vehicle.paused()); // loss during park is discarded on fresh bootstrap
        vehicle.resume(100).unwrap();
        handshake(&mut vehicle, &hw, 100);
        assert_eq!(vehicle.link().state, LinkState::Unqualified);
        assert!(hw.take_tx().is_empty());
    }
}

/// Pause cannot renew a TX deadline, cancel its partial frame or recover quarantine; clock reversal also quarantines.
#[test]
fn maintenance_never_recovers_a_quarantine_or_hides_a_tx_deadline() {
    for flush_stall in [false, true] {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
        coolant_request(&mut vehicle, &hw);
        hw.0.borrow_mut().flush_ready = !flush_stall;
        hw.0.borrow_mut().busy = !flush_stall;
        vehicle.request_pause(79).unwrap();
        tick(&mut vehicle, 79);
        assert!(!vehicle.paused());
        assert!(vehicle.resume(79).is_err()); // cannot cancel an incomplete frame
        tick(&mut vehicle, 179); // original TX began at78, not pause at79
        assert_eq!(vehicle.link().state, LinkState::Quarantined);
        assert!(vehicle.request_pause(180).is_err());
        assert!(vehicle.resume(180).is_err());
        tick(&mut vehicle, 100_000);
        assert_eq!(vehicle.link().state, LinkState::Quarantined);
    }
    let (mut vehicle, _) = new(ReceiveContract::Unqualified);
    vehicle.request_pause(5).unwrap();
    tick(&mut vehicle, 4);
    assert_eq!(vehicle.link().state, LinkState::Quarantined);
}

/// Qualified synthetic transport discovers coolant support and publishes only its matching decoded source value.
#[test]
fn qualified_session_discovers_support_and_reports_only_the_matching_value() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    coolant_request(&mut vehicle, &hw);
    tick(&mut vehicle, 79);
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
    hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
    tick(&mut vehicle, 80);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 80), Some(95.0));
    assert_eq!(vehicle.snapshot().quality(SensorId::Oil, 80), Quality::Unsupported);
    assert_eq!(vehicle.link().state, LinkState::Polling);
    assert_eq!(vehicle.link().diagnostics.completed, 2);
    assert!(vehicle.reset_statistics(1));
    assert_eq!(vehicle.snapshot().reset_generation(), 1);
}

/// Buffered replies remain unread until both flush and wire-busy report TX completion.
#[test]
fn buffered_response_is_not_consumed_until_tx_flush_and_busy_are_complete() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    coolant_request(&mut vehicle, &hw);
    hw.0.borrow_mut().flush_ready = false;
    tick(&mut vehicle, 79);
    hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
    tick(&mut vehicle, 80);
    assert_eq!(hw.0.borrow().rx.len(), 12);
    hw.0.borrow_mut().flush_ready = true;
    hw.0.borrow_mut().busy = true;
    tick(&mut vehicle, 81);
    assert_eq!(hw.0.borrow().rx.len(), 12);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 81), None);
    hw.0.borrow_mut().busy = false;
    tick(&mut vehicle, 82);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 82), Some(95.0));
}

/// RX faults before/after copying invalidate data before parsing/publication and trigger recovery.
#[test]
fn receive_fault_before_or_during_copy_invalidates_values_before_publication() {
    for after_copy in [false, true] {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
        coolant_request(&mut vehicle, &hw);
        tick(&mut vehicle, 79);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        hw.0.borrow_mut().fault_after_copy = after_copy;
        if !after_copy {
            hw.0.borrow_mut().rx_error = Some(IoError::Overrun);
        }
        tick(&mut vehicle, 80);
        assert_eq!(vehicle.snapshot().quality(SensorId::Water, 80), Quality::TransportError);
        assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 80), None);
        assert_eq!(vehicle.link().state, LinkState::Recovering);
        assert_eq!(vehicle.link().raw_records, 1); // capability record only
    }
}

/// Every partial 12-byte record split is discarded on loss before a new-epoch complete record can be retained.
#[test]
fn receive_loss_discards_every_partial_record_before_a_new_epoch() {
    for prefix in 1..12 {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
        handshake(&mut vehicle, &hw, 0);
        let bytes = record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]);
        hw.feed(&bytes[..prefix]);
        tick(&mut vehicle, 100);
        hw.0.borrow_mut().rx_error = Some(IoError::Framing);
        tick(&mut vehicle, 101);
        hw.feed(&bytes[prefix..]);
        handshake(&mut vehicle, &hw, 351);
        hw.feed(&bytes);
        tick(&mut vehicle, 410);
        assert_eq!(vehicle.link().raw_records, 1);
        assert_eq!(vehicle.raw().next().unwrap().record.data(), &bytes[4..]);
        assert!(vehicle.raw().next().unwrap().record.epoch() > 2);
    }
}

/// Silent ECU timeout backs off requests while preserving the initialized adapter and responsive service.
#[test]
fn silent_ecu_times_out_without_restarting_the_adapter_or_blocking_service() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    handshake(&mut vehicle, &hw, 0);
    tick(&mut vehicle, 57);
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
    tick(&mut vehicle, 558);
    assert_eq!(vehicle.link().diagnostics.timeouts, 1);
    assert_eq!(vehicle.link().state, LinkState::Polling);
    assert_eq!(hw.0.borrow().discards, 1);
    assert!(hw.take_tx().is_empty());
    tick(&mut vehicle, 1558);
    tick(&mut vehicle, 1559);
    assert_eq!(hw.take_tx().len(), 14);
}

/// TX stall, clock reversal, zero progress and oversized read counts quarantine the owner and stop future commands.
#[test]
fn tx_stall_clock_failure_and_invalid_port_counts_stop_future_commands() {
    for mode in 0..3 {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
        tick(&mut vehicle, 0);
        tick(&mut vehicle, 50);
        match mode {
            0 => {
                hw.0.borrow_mut().busy = true;
                tick(&mut vehicle, 51);
                tick(&mut vehicle, 151);
            }
            1 => tick(&mut vehicle, 49),
            _ => {
                hw.0.borrow_mut().limit = 0;
                tick(&mut vehicle, 51);
            }
        }
        assert_eq!(vehicle.link().state, LinkState::Quarantined);
        let writes = hw.0.borrow().writes;
        tick(&mut vehicle, 60_000);
        assert_eq!(hw.0.borrow().writes, writes);
    }
    let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
    handshake(&mut vehicle, &hw, 0);
    hw.0.borrow_mut().invalid_read_count = true;
    hw.feed(&[0; 12]);
    tick(&mut vehicle, 100);
    assert_eq!(vehicle.link().state, LinkState::Quarantined);
}

/// Repeated discard failure follows exact capped exponential retry delays without spinning or transmitting.
#[test]
fn recovery_retries_use_capped_backoff_and_never_spin_on_a_sticky_fault() {
    let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
    hw.0.borrow_mut().discard_fails = true;
    let mut now = 0;
    for (i, wait) in [250, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000]
        .iter()
        .enumerate()
    {
        tick(&mut vehicle, now);
        assert_eq!(hw.0.borrow().discards, i + 1);
        tick(&mut vehicle, now + wait - 1);
        assert_eq!(hw.0.borrow().discards, i + 1);
        assert_eq!(vehicle.link().state, LinkState::Recovering);
        now += wait;
    }
    assert!(hw.take_tx().is_empty());
}

/// Per-step reads consume at most 32 bytes; the 16-record trace reports exact overwrites and newest order.
#[test]
fn raw_trace_is_bounded_and_reports_overwrites_and_each_step_has_a_read_limit() {
    let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
    handshake(&mut vehicle, &hw, 0);
    for n in 0..32 {
        hw.feed(&record(0x7E8, [n; 8]));
    }
    for now in 100..112 {
        let before = hw.0.borrow().rx.len();
        tick(&mut vehicle, now);
        assert!(before - hw.0.borrow().rx.len() <= 32);
    }
    assert_eq!(vehicle.link().raw_records, 32);
    assert_eq!(vehicle.link().raw_overwrites, 16);
    assert_eq!(
        vehicle.raw().map(|v| v.record.data()[0]).collect::<Vec<_>>(),
        (16..32).collect::<Vec<_>>()
    );
}

/// A different responder violates the qualified receive contract, retaining raw evidence but revoking sample admission.
#[test]
fn selected_responder_contract_violation_fails_closed() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    handshake(&mut vehicle, &hw, 0);
    tick(&mut vehicle, 57);
    hw.feed(&record(0x7E9, [6, 0x41, 0, 8, 0, 0, 0, 0]));
    tick(&mut vehicle, 58);
    assert_eq!(vehicle.link().state, LinkState::Recovering);
    assert_eq!(vehicle.link().raw_records, 1);
    assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 58), None);
}

/// Bytes behind the final banner must drain at a full record boundary before a new capability TX can begin.
#[test]
fn old_record_after_final_banner_cannot_complete_a_new_capability_query() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    handshake_until_exit(&mut vehicle, &hw, 0);
    hw.feed(b"OK\r\nENTER DATA MODE\r\n");
    hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
    tick(&mut vehicle, 56); // 21 banner bytes + 11 bytes of an old reply
    assert_eq!(hw.0.borrow().rx.len(), 1);
    tick(&mut vehicle, 57);
    assert!(hw.take_tx().is_empty(), "old bytes must drain before query TX");
    assert_eq!(vehicle.link().diagnostics.completed, 0);
    assert_eq!(vehicle.link().raw_records, 1);
    tick(&mut vehicle, 58); // observed empty read, complete record boundary
    tick(&mut vehicle, 59);
    assert_eq!(hw.take_tx().len(), 14);
    hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
    tick(&mut vehicle, 60);
    assert_eq!(vehicle.link().diagnostics.completed, 1);
}

/// Every partial stale-record split blocks the next request until drained and cannot replace the last matching value.
#[test]
fn every_partial_record_must_drain_before_the_next_polling_request() {
    for prefix in 1..12 {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
        coolant_request(&mut vehicle, &hw);
        tick(&mut vehicle, 79);
        assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        tick(&mut vehicle, 80);
        let old = record(0x7E8, [3, 0x41, 5, 155, 0, 0, 0, 0]);
        hw.feed(&old[..prefix]);
        tick(&mut vehicle, 1080); // next coolant poll is due
        tick(&mut vehicle, 1081); // empty port, but incomplete parser record
        hw.feed(&old[prefix..]);
        tick(&mut vehicle, 1082);
        assert!(hw.take_tx().is_empty());
        assert_eq!(vehicle.link().diagnostics.completed, 2);
        assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 1082), Some(95.0));
        tick(&mut vehicle, 1083);
        tick(&mut vehicle, 1084);
        assert_eq!(hw.take_tx()[8], 5);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 130, 0, 0, 0, 0]));
        tick(&mut vehicle, 1085);
        assert_eq!(vehicle.link().diagnostics.completed, 3);
        assert_eq!(vehicle.snapshot().value_at(SensorId::Water, 1085), Some(90.0));
    }
}

/// Record age starts at its first byte, allows the 100ms boundary and requires recovery afterward despite later bytes.
#[test]
fn incomplete_record_deadline_is_fixed_inclusive_and_requires_a_new_epoch() {
    for prefix in 1..12 {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
        handshake(&mut vehicle, &hw, 0);
        let bytes = record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]);
        hw.feed(&bytes[..prefix]);
        tick(&mut vehicle, 100);
        if prefix < 11 {
            hw.feed(&bytes[prefix..prefix + 1]);
        }
        tick(&mut vehicle, 200); // more bytes cannot extend the first-byte age
        assert_eq!(vehicle.link().state, LinkState::Unqualified);
        tick(&mut vehicle, 201);
        assert_eq!(vehicle.link().state, LinkState::Recovering);
        assert_eq!(vehicle.link().raw_records, 0);
        hw.feed(&bytes[prefix..]);
        handshake(&mut vehicle, &hw, 451);
        hw.feed(&bytes);
        tick(&mut vehicle, 508);
        assert_eq!(vehicle.link().raw_records, 1);
        assert!(vehicle.raw().next().unwrap().record.epoch() > 2);
    }
}

/// A bounded but nonempty RX backlog cannot defer the active diagnostic response deadline.
#[test]
fn receive_backlog_cannot_starve_an_active_response_deadline() {
    let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8);
    handshake(&mut vehicle, &hw, 0);
    tick(&mut vehicle, 57);
    assert_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
    for _ in 0..16 {
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
    }
    tick(&mut vehicle, 558);
    assert!(!hw.0.borrow().rx.is_empty());
    assert_eq!(vehicle.link().diagnostics.timeouts, 1);
    assert_eq!(vehicle.link().state, LinkState::Polling);
    assert!(hw.take_tx().is_empty());
}

/// Parked acquisition advances timer/history publication without sampling transport or inventing measurements.
#[test]
fn parked_vehicle_forwards_timer_publication_without_transport_or_samples() {
    let (mut vehicle, hw) = new(ReceiveContract::Unqualified);
    vehicle.request_pause(0).unwrap();
    tick(&mut vehicle, 0);
    assert!(vehicle.paused());
    let mut displayed = vehicle.snapshot();
    let reads = hw.0.borrow().reads;
    tick(&mut vehicle, 2_000);
    let scrolled = vehicle.snapshot();
    assert_eq!(scrolled.sequence(), displayed.sequence());
    assert_eq!(scrolled.metadata(), displayed.metadata());
    assert_eq!(scrolled.sensors()[0].history().newest_ordinal(), 1);
    assert!(displayed.accept(scrolled));
    assert_eq!(hw.0.borrow().reads, reads);
}

/// Receive/tick activates an episode before a queued acknowledgment, rejecting an older watermark in the same pass.
#[test]
fn queued_command_observes_activation_from_the_same_vehicle_receive_pass() {
    use dashboard_host_validation::alarms::{RuleIndex, Status};
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::warning_state::WarningCommand;
    let mut raw = default_config();
    raw.widgets.truncate(1);
    raw.widgets[0] = default_widget(Channel::Water, 1, 1, raw.widgets[0].placement);
    raw.widgets[0].warning.enabled = true;
    raw.widgets[0].warning.applicability = Applicability::VehicleAndDemo;
    raw.widgets[0].warning.trigger = 90.;
    raw.widgets[0].warning.clear = 89.;
    raw.widgets[0].warning.on_ms = 1;
    let c = validate(raw).unwrap();
    let hw = Hardware::default();
    let mut vehicle = Vehicle::configured(
        hw.clone(),
        Profile {
            responder: 0x7E8,
            receive: ReceiveContract::PaddedStandardDataDlc8,
        },
        0,
        &c,
    )
    .unwrap();
    coolant_request(&mut vehicle, &hw);
    let mut replies = 0;
    let mut apply = false;
    for now in 79..2000 {
        if apply {
            let before = vehicle.snapshot();
            assert_eq!(before.warning_event_serial(), 0);
            vehicle.step_with_warning(
                &mut Context::from_waker(Waker::noop()),
                now,
                Some(WarningCommand {
                    request_id: 1,
                    run_id: before.warning_run_id().unwrap(),
                    observed_event_serial: 0,
                    rules: 1,
                }),
            );
            let after = vehicle.snapshot();
            assert_eq!(after.rule_status_at(RuleIndex::new(0).unwrap(), now), Status::Active);
            assert_eq!(after.warning_event_serial(), 1);
            assert_eq!(after.warning_command_result().rejected, 1);
            assert_eq!(after.warning_command_result().accepted, 0);
            let seq = after.sequence();
            let revision = after.publication_revision();
            vehicle.step_with_warning(
                &mut Context::from_waker(Waker::noop()),
                now,
                Some(WarningCommand {
                    request_id: 2,
                    run_id: after.warning_run_id().unwrap(),
                    observed_event_serial: 1,
                    rules: 1,
                }),
            );
            assert_eq!(vehicle.snapshot().sequence(), seq);
            assert_ne!(vehicle.snapshot().publication_revision(), revision);
            assert_eq!(vehicle.snapshot().warning_command_result().accepted, 1);
            return;
        }
        tick(&mut vehicle, now);
        let tx = hw.take_tx();
        if !tx.is_empty() {
            assert_eq!(tx[8], 5);
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
            replies += 1;
            apply = replies == 2;
        }
    }
    panic!("second qualified measurement not received");
}
