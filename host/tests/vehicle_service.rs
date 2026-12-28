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

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    extern crate alloc;
    use core::cell::RefCell;
    use core::task::{Context, Poll, Waker};
    use core::{mem, ptr};

    use dashboard_host_validation::diagnostics::service::{
        IoError,
        LinkState,
        PauseError,
        Port,
        Profile,
        ReceiveContract,
        Vehicle,
    };
    use dashboard_host_validation::samples::{Quality, SensorId};

    use self::alloc::collections::VecDeque;
    use self::alloc::rc::Rc;
    use super::checks::{Checked as _, check, check_eq};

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
        /// Receive queue failures sampled by the simulated port.
        faults: ReceiveFaults,
    }
    /// Independently injected receive and discard failures.
    #[derive(Default)]
    struct ReceiveFaults {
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
                faults: ReceiveFaults::default(),
            }
        }
    }
    /// Cloneable handle sharing one single-threaded UART model with owner and test driver.
    #[derive(Clone, Default)]
    struct Hardware(
        /// Shared register state; overlapping `RefCell` borrows panic.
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
        fn take_tx(&self) -> Vec<u8> { mem::take(&mut self.0.borrow_mut().sent) }
    }
    impl Port for Hardware {
        /// Copies queued data into `bytes`, counting reads; returns Pending when empty or a sticky error before
        /// copying. Injection may latch a fault after copying or return an impossible length; no waker is registered.
        fn poll_read(
            &mut self,
            _: &mut Context<'_>,
            bytes: &mut [u8],
        ) -> Poll<Result<usize, IoError>> {
            let mut state = self.0.borrow_mut();
            state.reads = state.reads.strict_add(1);
            if let Some(error) = state.faults.rx_error {
                return Poll::Ready(Err(error));
            }
            if state.rx.is_empty() {
                return Poll::Pending;
            }
            let n = bytes.len().min(state.rx.len());
            for (destination, byte) in bytes.iter_mut().zip(state.rx.drain(..n)) {
                *destination = byte;
            }
            if state.faults.fault_after_copy {
                state.faults.rx_error = Some(IoError::Overrun);
            }
            Poll::Ready(Ok(if state.faults.invalid_read_count {
                bytes.len().strict_add(1)
            } else {
                n
            }))
        }

        /// Appends at most the configured limit from `bytes`; returns Ready with accepted length, including injected
        /// zero progress.
        fn poll_write(
            &mut self,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<Result<usize, IoError>> {
            let mut state = self.0.borrow_mut();
            state.writes = state.writes.strict_add(1);
            let n = bytes.len().min(state.limit);
            state.sent.extend(bytes.iter().take(n).copied());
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
        fn rx_error(&self) -> Option<IoError> { self.0.borrow().faults.rx_error }

        /// Counts the attempt and returns injected Overrun unchanged, or clears RX/error state and returns success.
        fn discard_rx(&mut self) -> Result<(), IoError> {
            let mut state = self.0.borrow_mut();
            state.discards = state.discards.strict_add(1);
            if state.faults.discard_fails {
                return Err(IoError::Overrun);
            }
            state.rx.clear();
            state.faults.rx_error = None;
            Ok(())
        }
    }
    /// Returns a 0x7E8 owner with receive `contract` and shared fake hardware at 0ms.
    ///
    /// # Errors
    /// Reports a rejected responder profile.
    fn new(contract: ReceiveContract) -> Result<(Vehicle<'static, Hardware>, Hardware), String> {
        let hardware = Hardware::default();
        let vehicle = Vehicle::new(
            hardware.clone(),
            Profile {
                responder: 0x7E8,
                receive: contract,
            },
            0,
        )
        .checked()?;
        Ok((vehicle, hardware))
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
    /// Returns success after `vehicle` and `hw` exchange the escape and AT commands relative to `base`
    /// milliseconds and transmit AT+Q.
    ///
    /// # Errors
    /// Reports an invalid timestamp or a mismatch in the observed escape or command bytes.
    fn handshake_until_exit(
        vehicle: &mut Vehicle<'_, Hardware>,
        hw: &Hardware,
        base: u64,
    ) -> Result<(), String> {
        tick(vehicle, base);
        tick(vehicle, base.checked_add(50).checked()?);
        tick(vehicle, base.checked_add(51).checked()?);
        check_eq!(hw.take_tx(), b"+++");
        hw.feed(b"ENTER INTO SETTING MODE\r\n");
        tick(vehicle, base.checked_add(52).checked()?);
        tick(vehicle, base.checked_add(53).checked()?);
        check_eq!(hw.take_tx(), b"AT\r\n");
        hw.feed(b"OK\r\n");
        tick(vehicle, base.checked_add(54).checked()?);
        tick(vehicle, base.checked_add(55).checked()?);
        check_eq!(hw.take_tx(), b"AT+Q\r\n");
        Ok(())
    }
    /// Returns success after completing `vehicle` and `hw` bootstrap from `base` milliseconds and running a
    /// separate RX drain pass.
    ///
    /// # Errors
    /// Reports the first mismatched command or overflowing timestamp.
    fn handshake(
        vehicle: &mut Vehicle<'_, Hardware>,
        hw: &Hardware,
        base: u64,
    ) -> Result<(), String> {
        handshake_until_exit(vehicle, hw, base)?;
        hw.feed(b"OK\r\nENTER DATA MODE\r\n");
        tick(vehicle, base.checked_add(56).checked()?);
        tick(vehicle, base.checked_add(56).checked()?); // separate pass observes drained RX at a boundary
        Ok(())
    }
    /// Returns success after bootstrapping `vehicle` with `hw` at 0 ms, advertising coolant support and
    /// advancing to its due request at 78 ms.
    ///
    /// # Errors
    /// Reports an invalid handshake or incorrect capability query.
    fn coolant_request(
        vehicle: &mut Vehicle<'_, Hardware>,
        hw: &Hardware,
    ) -> Result<(), String> {
        handshake(vehicle, hw, 0)?;
        tick(vehicle, 57);
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
        hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
        tick(vehicle, 58);
        tick(vehicle, 78);
        Ok(())
    }

    /// Returns success if unqualified bootstrap retains raw records without issuing diagnostic requests or
    /// publishing decoded values.
    ///
    /// # Errors
    /// An unqualified link issued a command, lost raw data or published a vehicle value.
    #[test]
    fn unqualified_profile_records_raw_data_but_never_polls_can_or_publishes_values() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
        handshake(&mut vehicle, &hw, 0)?;
        check_eq!(vehicle.link().state, LinkState::Unqualified);
        for (i, data) in [[6, 0x41, 0, 8, 0, 0, 0, 0], [3, 0x41, 5, 135, 0, 0, 0, 0]]
            .iter()
            .enumerate()
        {
            hw.feed(&record(0x7E8, *data));
            tick(&mut vehicle, 100_u64.strict_add(u64::try_from(i).checked()?));
        }
        tick(&mut vehicle, 30_000);
        check!(hw.take_tx().is_empty());
        check_eq!(vehicle.link().raw_records, 2);
        check_eq!(vehicle.snapshot().quality(SensorId::Water, 30_000), Quality::Unknown);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 30_000), None);
        Ok(())
    }

    /// Returns success if recovery and maintenance retain the same configuration reference and inclusive
    /// 100 ms freshness policy across epochs.
    ///
    /// # Errors
    /// A restart changed the configuration owner or the inclusive 100 ms age boundary.
    #[test]
    fn configured_owner_preserves_selection_and_freshness_through_recovery_and_maintenance() -> Result<(), String> {
        use dashboard_host_validation::view_config::{Channel, default_config, validate};
        let mut draft = default_config();
        draft.sources.get_mut(Channel::Water.index()).checked()?.freshness_ms = 100;
        let config = validate(draft).checked()?;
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
        .checked()?;
        for (cycle, base) in [0, 1330, 2330].into_iter().enumerate() {
            handshake(&mut vehicle, &hw, base)?;
            tick(&mut vehicle, base.checked_add(57).checked()?);
            check_eq!(*hw.take_tx().get(8).checked()?, 0);
            hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
            tick(&mut vehicle, base.checked_add(58).checked()?);
            tick(&mut vehicle, base.checked_add(78).checked()?);
            tick(&mut vehicle, base.checked_add(79).checked()?);
            check_eq!(*hw.take_tx().get(8).checked()?, 5);
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
            tick(&mut vehicle, base.checked_add(80).checked()?);
            check_eq!(
                vehicle
                    .snapshot()
                    .value_at(SensorId::Water, base.checked_add(180).checked()?),
                Some(95.0)
            );
            check_eq!(
                vehicle
                    .snapshot()
                    .quality(SensorId::Water, base.checked_add(181).checked()?),
                Quality::Stale
            );
            check!(ptr::eq(
                ptr::from_ref(vehicle.configuration().checked()?),
                ptr::from_ref(&config)
            ));
            check!(vehicle.reset_statistics(u64::try_from(cycle).checked()?.strict_add(1)));
            check!(ptr::eq(
                ptr::from_ref(vehicle.configuration().checked()?),
                ptr::from_ref(&config)
            ));
            if cycle == 0 {
                hw.0.borrow_mut().faults.rx_error = Some(IoError::Overrun);
                tick(&mut vehicle, 1080);
                check_eq!(vehicle.link().state, LinkState::Recovering);
            } else if cycle == 1 {
                vehicle.request_pause(1500).checked()?;
                tick(&mut vehicle, 1500);
                check!(vehicle.paused());
                vehicle.resume(2330).checked()?;
            } else {
                check_eq!(cycle, 2, "final measurement after resume");
            }
            if cycle < 2 {
                check_eq!(
                    vehicle
                        .snapshot()
                        .value_at(SensorId::Water, base.checked_add(181).checked()?),
                    None
                );
            }
        }
        Ok(())
    }

    /// Returns success if valid and fallback settings leave an unqualified transport ineligible for polling
    /// even after maintenance restart.
    ///
    /// # Errors
    /// A fallback or configured source authorized polling after bootstrap or resume.
    #[test]
    fn runtime_fallback_or_enabled_sources_never_qualify_a_transport() -> Result<(), String> {
        use dashboard_host_validation::view_config::{default_config, load_at_boot, validate};
        for boxed in [
            Box::new(validate(default_config()).checked()?),
            Box::new(load_at_boot(b"bad config").config),
        ] {
            let config = *boxed;
            let hw = Hardware::default();
            let mut vehicle = Vehicle::configured(hw.clone(), Profile::UNQUALIFIED, 0, &config).checked()?;
            handshake(&mut vehicle, &hw, 0)?;
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
            tick(&mut vehicle, 100);
            tick(&mut vehicle, 10_000);
            check!(hw.take_tx().is_empty());
            check_eq!(vehicle.snapshot().value_at(SensorId::Water, 100), None);
            vehicle.request_pause(10_000).checked()?;
            tick(&mut vehicle, 10_000);
            vehicle.resume(11_000).checked()?;
            handshake(&mut vehicle, &hw, 11_000)?;
            check_eq!(vehicle.link().state, LinkState::Unqualified);
            check!(ptr::eq(
                ptr::from_ref(vehicle.configuration().checked()?),
                ptr::from_ref(&config)
            ));
            check!(hw.take_tx().is_empty());
        }
        Ok(())
    }

    /// Returns success if maintenance drains TX, flush and wire-busy before parking, leaves RX unread and
    /// starts fresh discovery on resume.
    ///
    /// # Errors
    /// The owner parked before draining accepted bytes or consumed a buffered reply while paused.
    #[test]
    fn maintenance_drains_every_byte_then_flush_and_busy_without_consuming_replies() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        coolant_request(&mut vehicle, &hw)?;
        hw.0.borrow_mut().limit = 1;
        hw.0.borrow_mut().flush_ready = false;
        tick(&mut vehicle, 79); // Only four of fourteen bytes have reached the UART.
        check_eq!(hw.0.borrow().sent.len(), 4);
        vehicle.request_pause(79).checked()?;
        check!(!vehicle.paused());
        check_eq!(vehicle.request_pause(80), Err(PauseError::State)); // cannot renew the drain deadline
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        for now in 80..85 {
            tick(&mut vehicle, now);
        }
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
        check!(!vehicle.paused());
        check_eq!(hw.0.borrow().rx.len(), 12);
        hw.0.borrow_mut().flush_ready = true;
        hw.0.borrow_mut().busy = true;
        tick(&mut vehicle, 85);
        check!(!vehicle.paused());
        hw.0.borrow_mut().busy = false;
        tick(&mut vehicle, 86);
        check!(vehicle.paused());
        check_eq!(vehicle.link().state, LinkState::Maintenance);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 86), None);
        let reads = hw.0.borrow().reads;
        for now in 87..1000 {
            tick(&mut vehicle, now);
        }
        check_eq!(hw.0.borrow().reads, reads);
        check!(hw.take_tx().is_empty());
        vehicle.resume(1000).checked()?;
        check!(!vehicle.paused());
        check_eq!(vehicle.resume(1000), Err(PauseError::State));
        hw.0.borrow_mut().limit = 24;
        handshake(&mut vehicle, &hw, 1000)?;
        tick(&mut vehicle, 1057);
        // Fresh epoch discovers capabilities, never reuses the old coolant reply.
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 1057), None);
        Ok(())
    }

    /// Returns success if unqualified and recovering owners wait for flush and wire idle before parking and
    /// restart with fresh bootstrap.
    ///
    /// # Errors
    /// A paused unqualified or recovering owner issued a request or lost recovery state.
    #[test]
    fn maintenance_can_pause_unqualified_or_recovering_owners_without_polling() -> Result<(), String> {
        for online in [false, true] {
            let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
            if online {
                handshake(&mut vehicle, &hw, 0)?;
            }
            vehicle.request_pause(60).checked()?;
            hw.0.borrow_mut().flush_ready = false;
            tick(&mut vehicle, 60);
            check!(!vehicle.paused());
            hw.0.borrow_mut().flush_ready = true;
            hw.0.borrow_mut().busy = true;
            tick(&mut vehicle, 61);
            check!(!vehicle.paused());
            hw.0.borrow_mut().busy = false;
            tick(&mut vehicle, 62);
            check!(vehicle.paused());
            hw.0.borrow_mut().faults.rx_error = Some(IoError::Overrun);
            tick(&mut vehicle, 100);
            check!(vehicle.paused()); // loss during park is discarded on fresh bootstrap
            vehicle.resume(100).checked()?;
            handshake(&mut vehicle, &hw, 100)?;
            check_eq!(vehicle.link().state, LinkState::Unqualified);
            check!(hw.take_tx().is_empty());
        }
        Ok(())
    }

    /// Returns success if pausing preserves TX deadlines and partial frames, quarantine stays latched and
    /// clock reversal also quarantines.
    ///
    /// # Errors
    /// An invalid pause or resume succeeded, or maintenance concealed a missed deadline.
    #[test]
    fn maintenance_never_recovers_a_quarantine_or_hides_a_tx_deadline() -> Result<(), String> {
        for flush_stall in [false, true] {
            let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
            coolant_request(&mut vehicle, &hw)?;
            hw.0.borrow_mut().flush_ready = !flush_stall;
            hw.0.borrow_mut().busy = !flush_stall;
            vehicle.request_pause(79).checked()?;
            tick(&mut vehicle, 79);
            check!(!vehicle.paused());
            check_eq!(vehicle.resume(79), Err(PauseError::State)); // cannot cancel an incomplete frame
            tick(&mut vehicle, 179); // original TX began at78, not pause at79
            check_eq!(vehicle.link().state, LinkState::Quarantined);
            check_eq!(vehicle.request_pause(180), Err(PauseError::State));
            check_eq!(vehicle.resume(180), Err(PauseError::State));
            tick(&mut vehicle, 100_000);
            check_eq!(vehicle.link().state, LinkState::Quarantined);
        }
        let (mut vehicle, _) = new(ReceiveContract::Unqualified)?;
        vehicle.request_pause(5).checked()?;
        tick(&mut vehicle, 4);
        check_eq!(vehicle.link().state, LinkState::Quarantined);
        Ok(())
    }

    /// Qualified synthetic transport discovers coolant support and publishes only its matching decoded source value.
    ///
    /// # Errors
    /// The capability exchange, PID selection or returned coolant sample diverged.
    #[test]
    fn qualified_session_discovers_support_and_reports_only_the_matching_value() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        coolant_request(&mut vehicle, &hw)?;
        tick(&mut vehicle, 79);
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        tick(&mut vehicle, 80);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 80), Some(95.0));
        check_eq!(vehicle.snapshot().quality(SensorId::Oil, 80), Quality::Unsupported);
        check_eq!(vehicle.link().state, LinkState::Polling);
        check_eq!(vehicle.link().diagnostics.completed, 2);
        check!(vehicle.reset_statistics(1));
        check_eq!(vehicle.snapshot().reset_generation(), 1);
        Ok(())
    }

    /// Returns success if buffered replies remain unread until flush and wire-busy both indicate TX
    /// completion.
    ///
    /// # Errors
    /// A reply escaped the pending flush or busy-wire fence.
    #[test]
    fn buffered_response_is_not_consumed_until_tx_flush_and_busy_are_complete() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        coolant_request(&mut vehicle, &hw)?;
        hw.0.borrow_mut().flush_ready = false;
        tick(&mut vehicle, 79);
        hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        tick(&mut vehicle, 80);
        check_eq!(hw.0.borrow().rx.len(), 12);
        hw.0.borrow_mut().flush_ready = true;
        hw.0.borrow_mut().busy = true;
        tick(&mut vehicle, 81);
        check_eq!(hw.0.borrow().rx.len(), 12);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 81), None);
        hw.0.borrow_mut().busy = false;
        tick(&mut vehicle, 82);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 82), Some(95.0));
        Ok(())
    }

    /// Returns success if receive faults before or during copying invalidate data before publication and
    /// trigger recovery.
    ///
    /// # Errors
    /// A receive error reached publication with stale data still marked valid.
    #[test]
    fn receive_fault_before_or_during_copy_invalidates_values_before_publication() -> Result<(), String> {
        for after_copy in [false, true] {
            let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
            coolant_request(&mut vehicle, &hw)?;
            tick(&mut vehicle, 79);
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
            hw.0.borrow_mut().faults.fault_after_copy = after_copy;
            if !after_copy {
                hw.0.borrow_mut().faults.rx_error = Some(IoError::Overrun);
            }
            tick(&mut vehicle, 80);
            check_eq!(vehicle.snapshot().quality(SensorId::Water, 80), Quality::TransportError);
            check_eq!(vehicle.snapshot().value_at(SensorId::Water, 80), None);
            check_eq!(vehicle.link().state, LinkState::Recovering);
            check_eq!(vehicle.link().raw_records, 1); // capability record only
        }
        Ok(())
    }

    /// Returns success if each partial 12-byte record is discarded on loss before accepting a complete
    /// record in a fresh epoch.
    ///
    /// # Errors
    /// A partial record crossed a receive-loss boundary or the epoch failed to advance.
    #[test]
    fn receive_loss_discards_every_partial_record_before_a_new_epoch() -> Result<(), String> {
        for prefix in 1..12 {
            let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
            handshake(&mut vehicle, &hw, 0)?;
            let bytes = record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]);
            hw.feed(bytes.get(..prefix).checked()?);
            tick(&mut vehicle, 100);
            hw.0.borrow_mut().faults.rx_error = Some(IoError::Framing);
            tick(&mut vehicle, 101);
            hw.feed(bytes.get(prefix..).checked()?);
            handshake(&mut vehicle, &hw, 351)?;
            hw.feed(&bytes);
            tick(&mut vehicle, 410);
            check_eq!(vehicle.link().raw_records, 1);
            check_eq!(vehicle.raw().next().checked()?.record.data(), &bytes[4..]);
            check!(vehicle.raw().next().checked()?.record.epoch() > 2);
        }
        Ok(())
    }

    /// Returns success if a silent ECU triggers backoff without blocking the service or restarting the
    /// initialized adapter.
    ///
    /// # Errors
    /// Silence produced the wrong timeout count, restarted bootstrap or prevented further progress.
    #[test]
    fn silent_ecu_times_out_without_restarting_the_adapter_or_blocking_service() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        handshake(&mut vehicle, &hw, 0)?;
        tick(&mut vehicle, 57);
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
        tick(&mut vehicle, 558);
        check_eq!(vehicle.link().diagnostics.timeouts, 1);
        check_eq!(vehicle.link().state, LinkState::Polling);
        check_eq!(hw.0.borrow().discards, 1);
        check!(hw.take_tx().is_empty());
        tick(&mut vehicle, 1558);
        tick(&mut vehicle, 1559);
        check_eq!(hw.take_tx().len(), 14);
        Ok(())
    }

    /// Returns success if stalled TX, clock reversal, zero progress and oversized reads quarantine the
    /// owner and stop later commands.
    ///
    /// # Errors
    /// A failed transfer, regressed clock or invalid port count allowed later commands.
    #[test]
    fn tx_stall_clock_failure_and_invalid_port_counts_stop_future_commands() -> Result<(), String> {
        for mode in 0_i32..3_i32 {
            let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
            tick(&mut vehicle, 0);
            tick(&mut vehicle, 50);
            match mode {
                0_i32 => {
                    hw.0.borrow_mut().busy = true;
                    tick(&mut vehicle, 51);
                    tick(&mut vehicle, 151);
                }
                1_i32 => tick(&mut vehicle, 49),
                _ => {
                    hw.0.borrow_mut().limit = 0;
                    tick(&mut vehicle, 51);
                }
            }
            check_eq!(vehicle.link().state, LinkState::Quarantined);
            let writes = hw.0.borrow().writes;
            tick(&mut vehicle, 60_000);
            check_eq!(hw.0.borrow().writes, writes);
        }
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
        handshake(&mut vehicle, &hw, 0)?;
        hw.0.borrow_mut().faults.invalid_read_count = true;
        hw.feed(&[0; 12]);
        tick(&mut vehicle, 100);
        check_eq!(vehicle.link().state, LinkState::Quarantined);
        Ok(())
    }

    /// Returns success if repeated discard failure follows capped exponential retry delays without spinning
    /// or transmitting.
    ///
    /// # Errors
    /// A discard attempt fell outside its retry window or exceeded the per-step budget.
    #[test]
    fn recovery_retries_use_capped_backoff_and_never_spin_on_a_sticky_fault() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
        hw.0.borrow_mut().faults.discard_fails = true;
        let mut now = 0;
        for (i, wait) in [250, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000]
            .iter()
            .enumerate()
        {
            tick(&mut vehicle, now);
            check_eq!(hw.0.borrow().discards, i + 1);
            tick(&mut vehicle, now + wait - 1);
            check_eq!(hw.0.borrow().discards, i + 1);
            check_eq!(vehicle.link().state, LinkState::Recovering);
            now += wait;
        }
        check!(hw.take_tx().is_empty());
        Ok(())
    }

    /// Returns success if each step reads at most 32 bytes and the 16-record trace reports exact overwrites
    /// and newest order.
    ///
    /// # Errors
    /// The raw ring contents, overwrite count or per-step read budget diverged.
    #[test]
    fn raw_trace_is_bounded_and_reports_overwrites_and_each_step_has_a_read_limit() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
        handshake(&mut vehicle, &hw, 0)?;
        for n in 0..32 {
            hw.feed(&record(0x7E8, [n; 8]));
        }
        for now in 100..112 {
            let before = hw.0.borrow().rx.len();
            tick(&mut vehicle, now);
            check!(before - hw.0.borrow().rx.len() <= 32);
        }
        check_eq!(vehicle.link().raw_records, 32);
        check_eq!(vehicle.link().raw_overwrites, 16);
        check_eq!(
            vehicle.raw().map(|entry| entry.record.data()[0]).collect::<Vec<_>>(),
            (16..32).collect::<Vec<_>>()
        );
        Ok(())
    }

    /// Returns success if a foreign responder revokes sample admission while retaining raw evidence.
    ///
    /// # Errors
    /// An invalid selected response entered the qualified sample stream.
    #[test]
    fn selected_responder_contract_violation_fails_closed() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        handshake(&mut vehicle, &hw, 0)?;
        tick(&mut vehicle, 57);
        hw.feed(&record(0x7E9, [6, 0x41, 0, 8, 0, 0, 0, 0]));
        tick(&mut vehicle, 58);
        check_eq!(vehicle.link().state, LinkState::Recovering);
        check_eq!(vehicle.link().raw_records, 1);
        check_eq!(vehicle.snapshot().value_at(SensorId::Water, 58), None);
        Ok(())
    }

    /// Returns success if records after the final banner drain to a full boundary before capability TX and
    /// cannot satisfy discovery.
    ///
    /// # Errors
    /// A pre-query record satisfied discovery or changed the next request.
    #[test]
    fn old_record_after_final_banner_cannot_complete_a_new_capability_query() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        handshake_until_exit(&mut vehicle, &hw, 0)?;
        hw.feed(b"OK\r\nENTER DATA MODE\r\n");
        hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
        tick(&mut vehicle, 56); // 21 banner bytes + 11 bytes of an old reply
        check_eq!(hw.0.borrow().rx.len(), 1);
        tick(&mut vehicle, 57);
        check!(hw.take_tx().is_empty(), "old bytes must drain before query TX");
        check_eq!(vehicle.link().diagnostics.completed, 0);
        check_eq!(vehicle.link().raw_records, 1);
        tick(&mut vehicle, 58); // observed empty read, complete record boundary
        tick(&mut vehicle, 59);
        check_eq!(hw.take_tx().len(), 14);
        hw.feed(&record(0x7E8, [6, 0x41, 0, 8, 0, 0, 0, 0]));
        tick(&mut vehicle, 60);
        check_eq!(vehicle.link().diagnostics.completed, 1);
        Ok(())
    }

    /// Returns success if each stale prefix blocks the next request until drained while preserving the
    /// previous matching value.
    ///
    /// # Errors
    /// Polling started before the scripted partial record drained.
    #[test]
    fn every_partial_record_must_drain_before_the_next_polling_request() -> Result<(), String> {
        for prefix in 1..12 {
            let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
            coolant_request(&mut vehicle, &hw)?;
            tick(&mut vehicle, 79);
            check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]);
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
            tick(&mut vehicle, 80);
            let old = record(0x7E8, [3, 0x41, 5, 155, 0, 0, 0, 0]);
            hw.feed(old.get(..prefix).checked()?);
            tick(&mut vehicle, 1080); // next coolant poll is due
            tick(&mut vehicle, 1081); // empty port, but incomplete parser record
            hw.feed(old.get(prefix..).checked()?);
            tick(&mut vehicle, 1082);
            check!(hw.take_tx().is_empty());
            check_eq!(vehicle.link().diagnostics.completed, 2);
            check_eq!(vehicle.snapshot().value_at(SensorId::Water, 1082), Some(95.0));
            tick(&mut vehicle, 1083);
            tick(&mut vehicle, 1084);
            check_eq!(*hw.take_tx().get(8).checked()?, 5);
            hw.feed(&record(0x7E8, [3, 0x41, 5, 130, 0, 0, 0, 0]));
            tick(&mut vehicle, 1085);
            check_eq!(vehicle.link().diagnostics.completed, 3);
            check_eq!(vehicle.snapshot().value_at(SensorId::Water, 1085), Some(90.0));
        }
        Ok(())
    }

    /// Returns success if record age starts with the first byte, admits exactly 100 ms and requires a fresh
    /// epoch afterward despite later bytes.
    ///
    /// # Errors
    /// The partial-frame deadline moved or input resumed without a fresh epoch.
    #[test]
    fn incomplete_record_deadline_is_fixed_inclusive_and_requires_a_new_epoch() -> Result<(), String> {
        for prefix in 1..12 {
            let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
            handshake(&mut vehicle, &hw, 0)?;
            let bytes = record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]);
            hw.feed(bytes.get(..prefix).checked()?);
            tick(&mut vehicle, 100);
            if prefix < 11 {
                hw.feed(bytes.get(prefix..=prefix).checked()?);
            }
            tick(&mut vehicle, 200); // more bytes cannot extend the first-byte age
            check_eq!(vehicle.link().state, LinkState::Unqualified);
            tick(&mut vehicle, 201);
            check_eq!(vehicle.link().state, LinkState::Recovering);
            check_eq!(vehicle.link().raw_records, 0);
            hw.feed(bytes.get(prefix..).checked()?);
            handshake(&mut vehicle, &hw, 451)?;
            hw.feed(&bytes);
            tick(&mut vehicle, 508);
            check_eq!(vehicle.link().raw_records, 1);
            check!(vehicle.raw().next().checked()?.record.epoch() > 2);
        }
        Ok(())
    }

    /// Returns success if a nonempty bounded receive backlog cannot postpone an active diagnostic response
    /// deadline.
    ///
    /// # Errors
    /// A pending receive backlog postponed response timeout accounting.
    #[test]
    fn receive_backlog_cannot_starve_an_active_response_deadline() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::PaddedStandardDataDlc8)?;
        handshake(&mut vehicle, &hw, 0)?;
        tick(&mut vehicle, 57);
        check_eq!(hw.take_tx(), [0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
        for _ in 0_i32..16_i32 {
            hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
        }
        tick(&mut vehicle, 558);
        check!(!hw.0.borrow().rx.is_empty());
        check_eq!(vehicle.link().diagnostics.timeouts, 1);
        check_eq!(vehicle.link().state, LinkState::Polling);
        check!(hw.take_tx().is_empty());
        Ok(())
    }

    /// Returns success if parked acquisition publishes timer and history progress without accessing
    /// transport or inventing samples.
    ///
    /// # Errors
    /// A parked owner lost a timed publication or consumed transport input.
    #[test]
    fn parked_vehicle_forwards_timer_publication_without_transport_or_samples() -> Result<(), String> {
        let (mut vehicle, hw) = new(ReceiveContract::Unqualified)?;
        vehicle.request_pause(0).checked()?;
        tick(&mut vehicle, 0);
        check!(vehicle.paused());
        let mut displayed = vehicle.snapshot();
        let reads = hw.0.borrow().reads;
        tick(&mut vehicle, 2_000);
        let scrolled = vehicle.snapshot();
        check_eq!(scrolled.sequence(), displayed.sequence());
        check_eq!(scrolled.metadata(), displayed.metadata());
        check_eq!(scrolled.sensors()[0].history().newest_ordinal(), 1);
        check!(displayed.accept(scrolled));
        check_eq!(hw.0.borrow().reads, reads);
        Ok(())
    }

    /// Returns success if receive and tick activate an episode before a queued acknowledgment so an older
    /// watermark is rejected in the same pass.
    ///
    /// # Errors
    /// The warning command used the wrong activation generation or the second reply never arrived.
    #[test]
    fn queued_command_observes_activation_from_the_same_vehicle_receive_pass() -> Result<(), String> {
        use dashboard_host_validation::alarms::{RuleIndex, Status};
        use dashboard_host_validation::view_config::*;
        use dashboard_host_validation::warning_state::WarningCommand;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        let widget = raw.widgets.first_mut().checked()?;
        *widget = default_widget(Channel::Water, 1, 1, widget.placement);
        widget.warning.enabled = true;
        widget.warning.applicability = Applicability::VehicleAndDemo;
        widget.warning.trigger = 90.;
        widget.warning.clear = 89.;
        widget.warning.on_ms = 1;
        let config = validate(raw).checked()?;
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
        .checked()?;
        coolant_request(&mut vehicle, &hw)?;
        let mut replies = 0_i32;
        let mut apply = false;
        for now in 79..2000 {
            if apply {
                let before = vehicle.snapshot();
                check_eq!(before.warning_event_serial(), 0);
                vehicle.step_with_warning(
                    &mut Context::from_waker(Waker::noop()),
                    now,
                    Some(WarningCommand {
                        request_id: 1,
                        run_id: before.warning_run_id().checked()?,
                        observed_event_serial: 0,
                        rules: 1,
                    }),
                );
                let after = vehicle.snapshot();
                check_eq!(after.rule_status_at(RuleIndex::new(0).checked()?, now), Status::Active);
                check_eq!(after.warning_event_serial(), 1);
                check_eq!(after.warning_command_result().rejected, 1);
                check_eq!(after.warning_command_result().accepted, 0);
                let seq = after.sequence();
                let revision = after.publication_revision();
                vehicle.step_with_warning(
                    &mut Context::from_waker(Waker::noop()),
                    now,
                    Some(WarningCommand {
                        request_id: 2,
                        run_id: after.warning_run_id().checked()?,
                        observed_event_serial: 1,
                        rules: 1,
                    }),
                );
                check_eq!(vehicle.snapshot().sequence(), seq);
                check!(vehicle.snapshot().publication_revision() != revision);
                check_eq!(vehicle.snapshot().warning_command_result().accepted, 1);
                return Ok(());
            }
            tick(&mut vehicle, now);
            let tx = hw.take_tx();
            if !tx.is_empty() {
                check_eq!(*tx.get(8).checked()?, 5);
                hw.feed(&record(0x7E8, [3, 0x41, 5, 135, 0, 0, 0, 0]));
                replies += 1_i32;
                apply = replies == 2_i32;
            }
        }
        Err("second qualified measurement not received".to_owned())
    }
}
