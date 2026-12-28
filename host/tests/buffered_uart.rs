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
#![deny(clippy::print_stderr, clippy::print_stdout)]
//! Exercise the exact software functions used by the vendored IRQ driver.

#[cfg(test)]
extern crate alloc;

/// UART ring operations.
#[path = "../../firmware/vendor/embassy-rp/src/uart/buffered_io.rs"]
pub mod io;
/// Shared lifetime guard for the measured ring and these software checks.
#[path = "../benches/uart_fixture/cases.rs"]
pub mod uart_fixture;

#[cfg(test)]
mod tests {
    //! Simulate single-owner IRQ ring traffic, wakeups and FIFO backpressure.
    use core::panic::AssertUnwindSafe;
    use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};
    use core::time::Duration;
    use std::panic::{catch_unwind, resume_unwind};
    use std::thread;
    use std::time::Instant;

    use embassy_sync::waitqueue::AtomicWaker;

    use super::alloc::sync::Arc;
    use super::alloc::task::Wake;
    use super::{io, uart_fixture};

    /// Count of explicit task wakes for register-before-rearm ordering checks.
    #[derive(Default)]
    struct WakeCount(
        /// Sequentially consistent notification count, initially zero.
        AtomicUsize,
    );
    impl Wake for WakeCount {
        /// Consumes this `self` reference and records one notification.
        fn wake(self: Arc<Self>) {
            assert_ne!(
                self.0.fetch_add(1, Ordering::SeqCst),
                usize::MAX,
                "wake counter overflow"
            );
        }

        /// Records one notification while retaining the borrowed `self` reference.
        fn wake_by_ref(self: &Arc<Self>) {
            assert_ne!(
                self.0.fetch_add(1, Ordering::SeqCst),
                usize::MAX,
                "wake counter overflow"
            );
        }
    }
    /// Repeated same-core claims coexist; wrong/invalid core claims panic before mutating ownership.
    ///
    /// # Panics
    /// Fails if a rejected claim changes the owner or a valid claim fails.
    #[test]
    fn irq_claim_allows_same_core_halves_and_rejects_other_cores_without_mutation() {
        for core in 0..=1 {
            let owner = AtomicU8::new(0);
            for _ in 0..3_u8 {
                critical_section::with(|cs| io::claim_irq_core(&owner, core, cs));
                assert_eq!(owner.load(Ordering::Acquire), core + 1);
            }
            for wrong_core in [1 - core, 2, u8::MAX] {
                assert!(
                    catch_unwind(|| {
                        critical_section::with(|cs| io::claim_irq_core(&owner, wrong_core, cs));
                    })
                    .is_err()
                );
                assert_eq!(owner.load(Ordering::Acquire), core + 1);
            }
            // HAL releases only after both rings and its local IRQ are disabled.
            owner.store(0, Ordering::Release);
            critical_section::with(|cs| io::claim_irq_core(&owner, 1 - core, cs));
            assert_eq!(owner.load(Ordering::Acquire), 2 - core);
        }
    }

    /// RX registers its waiter before rearming so an immediate producer wake is retained for the next poll.
    ///
    /// # Panics
    /// Fails if a wake is lost or the producer byte is consumed too early.
    #[test]
    fn rx_pending_registers_before_rearming_and_no_wakeup_is_lost() {
        let mut bytes = [0; 16];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        assert!(ring.is_empty(), "fresh fixture");
        let errors = AtomicU8::new(0);
        let waker = AtomicWaker::new();
        let count = Arc::new(WakeCount::default());
        let wake = Waker::from(Arc::clone(&count));
        let cx = Context::from_waker(&wake);
        let mut out = [0; 4];
        assert_eq!(
            io::poll_read(&mut reader, &errors, &waker, &cx, &mut out, || {
                assert!(writer.push_one(42));
                waker.wake();
            }),
            Poll::Pending
        );
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert_eq!(io::try_read(&mut reader, &errors, &mut out, || {}), Poll::Ready(Ok(1)));
        assert_eq!(out[0], 42);
    }

    /// Every injected fault position/wrap blocks both prefix and later bytes until explicit drain/reset.
    ///
    /// # Panics
    /// Fails if sticky errors leak data or prevent recovery after reset.
    #[test]
    fn every_fault_position_and_ring_wrap_blocks_prefix_and_post_fault_bytes_until_reset() {
        for offset in 0..32_usize {
            for fault_at in 0..=12_u8 {
                let mut bytes = [0; 32];
                let mut fixture = uart_fixture::Fixture::new(&mut bytes);
                let (ring, mut reader, mut writer) = fixture.split();
                assert!(ring.is_empty(), "fresh fixture");
                for _ in 0..offset {
                    assert!(writer.push_one(0));
                }
                reader.pop_done(offset);
                let errors = AtomicU8::new(0);
                let mut at = 0;
                let mut committed = 0;
                while errors.load(Ordering::Acquire) == 0 {
                    committed += io::fill_rx(&mut writer, &errors, 32, || {
                        let result = if at == fault_at { Err(8) } else { Ok(at) };
                        at += 1;
                        Some(result)
                    });
                }
                assert_eq!(
                    committed,
                    usize::from(fault_at),
                    "only bytes preceding the fault are committed"
                );
                assert_eq!(at, fault_at + 1);
                let mut polled = false;
                assert_eq!(
                    io::fill_rx(&mut writer, &errors, 32, || {
                        polled = true;
                        None
                    }),
                    0
                );
                assert!(!polled, "must not consume after fault");
                for _ in 0..3_u8 {
                    let mut out = [0xA5; 32];
                    let mut rearmed = false;
                    assert_eq!(
                        io::try_read(&mut reader, &errors, &mut out, || rearmed = true),
                        Poll::Ready(Err(8))
                    );
                    assert!(!rearmed, "must not rearm");
                    assert_eq!(out, [0xA5; 32]);
                }
                // Driver reset drains both ring spans and the hardware FIFO while
                // IRQs are masked. Clearing an error alone is never a boundary.
                while !ring.is_empty() {
                    let count = reader.pop_slice().len();
                    reader.pop_done(count);
                }
                errors.store(0, Ordering::Release);
                assert!(writer.push_one(99));
                let mut out = [0; 2];
                assert_eq!(io::try_read(&mut reader, &errors, &mut out, || {}), Poll::Ready(Ok(1)));
                assert_eq!(out[0], 99);
            }
        }
    }

    /// A fault latched during rearm rejects the copied chunk and accumulates sticky fault bits.
    ///
    /// # Panics
    /// Fails if the rearm race loses or clears an error bit.
    #[test]
    fn fault_during_rearm_discards_the_returned_chunk_and_remains_sticky() {
        let mut bytes = [0; 8];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        assert!(ring.is_empty(), "fresh fixture");
        assert!(writer.push_one(1));
        let errors = AtomicU8::new(0);
        let mut out = [0; 8];
        assert_eq!(
            io::try_read(&mut reader, &errors, &mut out, || io::latch_error(&errors, 1)),
            Poll::Ready(Err(1))
        );
        io::latch_error(&errors, 8);
        assert_eq!(errors.load(Ordering::Acquire), 9);
        let mut rearmed = false;
        assert_eq!(
            io::try_read(&mut reader, &errors, &mut out, || rearmed = true),
            Poll::Ready(Err(9))
        );
        assert!(!rearmed, "fault must keep reception masked");
    }

    /// Full TX and nonempty flush register before kicking the consumer, preventing lost readiness wakes.
    ///
    /// # Panics
    /// Fails if a producer or flush waiter misses its wake.
    #[test]
    fn full_tx_ring_and_pending_flush_pend_after_registering_the_waker() {
        let mut bytes = [0; 8];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        assert!(ring.is_empty(), "fresh fixture");
        for byte in 0..8 {
            assert!(writer.push_one(byte));
        }
        let waker = AtomicWaker::new();
        let count = Arc::new(WakeCount::default());
        let wake = Waker::from(Arc::clone(&count));
        let cx = Context::from_waker(&wake);
        assert_eq!(
            io::poll_write(&mut writer, &waker, &cx, &[9], || {
                reader.pop_done(8);
                waker.wake();
            }),
            Poll::Pending
        );
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert_eq!(io::poll_write(&mut writer, &waker, &cx, &[9], || {}), Poll::Ready(1));
        assert_eq!(
            io::poll_flush(ring, &waker, &cx, || {
                reader.pop_done(1);
                waker.wake();
            }),
            Poll::Pending
        );
        assert_eq!(count.0.load(Ordering::SeqCst), 2);
        let mut kicked = false;
        assert_eq!(io::poll_flush(ring, &waker, &cx, || kicked = true), Poll::Ready(()));
        assert!(!kicked, "no kick when empty");
    }

    /// All tested ring offsets/capacities preserve byte order and respect FIFO acceptance plus the IRQ work budget.
    ///
    /// # Panics
    /// Fails if draining changes byte order or exceeds the budget.
    #[test]
    fn tx_drain_crosses_every_ring_wrap_and_honors_fifo_capacity_and_work_budget() {
        for capacity in 1..=64 {
            for offset in 0..capacity {
                for fifo in [0, 1, 4, 32, 64] {
                    let mut bytes = vec![0; capacity];
                    let mut fixture = uart_fixture::Fixture::new(&mut bytes);
                    let (ring, mut reader, mut writer) = fixture.split();
                    assert!(ring.is_empty(), "fresh fixture");
                    for _ in 0..offset {
                        assert!(writer.push_one(0));
                    }
                    reader.pop_done(offset);
                    for byte in (0..=u8::MAX).take(capacity) {
                        assert!(writer.push_one(byte));
                    }
                    let mut got = Vec::new();
                    let count = io::drain_tx(&mut reader, 32, |byte| {
                        if got.len() == fifo {
                            return false;
                        }
                        got.push(byte);
                        true
                    });
                    let expected = capacity.min(fifo).min(32);
                    assert_eq!(count, expected);
                    assert_eq!(got, (0..=u8::MAX).take(expected).collect::<Vec<_>>());
                    assert_eq!(ring.available(), capacity - expected);
                    let drained = io::drain_tx(&mut reader, capacity, |byte| {
                        got.push(byte);
                        true
                    });
                    assert_eq!(drained, capacity - expected, "drain remaining bytes");
                    assert_eq!(got, (0..=u8::MAX).take(capacity).collect::<Vec<_>>());
                    assert!(ring.is_empty());
                }
            }
        }
    }

    /// Rejecting a byte after accepting a prefix must stop this IRQ, even if the
    /// FIFO immediately frees space. The next drain retries that same byte first.
    ///
    /// # Panics
    /// Fails if a refused byte is retried in the same drain, dropped or reordered.
    #[test]
    fn fifo_refusal_ends_the_current_drain_after_committing_the_prefix() {
        let mut bytes = [0; 4];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        for byte in [1, 2, 3] {
            assert!(writer.push_one(byte), "queue fits");
        }
        let mut attempts = Vec::new();
        let sent = io::drain_tx(&mut reader, 32, |byte| {
            attempts.push(byte);
            attempts.len() != 2
        });
        assert_eq!(sent, 1, "commit only the accepted prefix");
        assert_eq!(attempts, [1, 2], "stop at the first refusal");
        assert_eq!(ring.available(), 2, "refused byte remains queued");
        assert_eq!(io::drain_tx(&mut reader, 0, |_| true), 0);
        let mut remaining = Vec::new();
        assert_eq!(
            io::drain_tx(&mut reader, 2, |byte| {
                remaining.push(byte);
                true
            }),
            2
        );
        assert_eq!(remaining, [2, 3], "resume with the refused byte");
        assert!(ring.is_empty(), "all bytes consumed");
    }

    /// Oversized consume panics before advancing indices, leaving the existing byte intact.
    ///
    /// # Panics
    /// Fails if an oversized claim succeeds or changes the ring.
    #[test]
    fn oversized_consume_cannot_corrupt_the_ring_indices() {
        let mut bytes = [0; 8];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        assert!(ring.is_empty(), "fresh fixture");
        assert!(writer.push_one(42));
        for amount in [2, 8, usize::MAX] {
            let result = catch_unwind(AssertUnwindSafe(|| io::consume_rx(&mut reader, amount)));
            assert!(result.is_err());
            assert_eq!(ring.available(), 1);
            assert_eq!(reader.pop_slice(), &[42]);
        }
        io::consume_rx(&mut reader, 1);
        assert!(ring.is_empty());
    }

    /// Concurrent publication preserves the ordered prefix and exposes a terminal fault within ten seconds.
    ///
    /// At most one ring plus output chunk may be withheld at the sticky fault boundary.
    ///
    /// # Panics
    /// Fails if the producer fails or the consumer misses the fault deadline or ordered prefix.
    #[test]
    fn concurrent_rx_publication_preserves_order_and_stops_at_the_fault() {
        /// Number of bytes produced before injecting the terminal RX error.
        const TOTAL: usize = 100_000;
        let mut bytes = [0; 31];
        let mut fixture = uart_fixture::Fixture::new(&mut bytes);
        let (ring, mut reader, mut writer) = fixture.split();
        assert!(ring.is_empty(), "fresh fixture");
        let errors = AtomicU8::new(0);
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let producer = scope.spawn(|| {
                let mut sequence = 0_usize;
                while !stop.load(Ordering::Acquire) && errors.load(Ordering::Acquire) == 0 {
                    let start = sequence;
                    let written = io::fill_rx(&mut writer, &errors, 32, || {
                        if sequence == TOTAL {
                            return Some(Err(8));
                        }
                        let byte = sequence.to_le_bytes()[0];
                        sequence += 1;
                        Some(Ok(byte))
                    });
                    assert_eq!(written, sequence - start, "publish exactly the produced bytes");
                    thread::yield_now();
                }
                sequence
            });
            let started = Instant::now();
            let mut received = Vec::new();
            let fault = loop {
                let mut out = [0; 7];
                match io::try_read(&mut reader, &errors, &mut out, || {}) {
                    Poll::Ready(Ok(size)) => {
                        assert!(size <= out.len(), "RX exceeded destination");
                        received.extend_from_slice(out.split_at(size).0);
                    }
                    Poll::Ready(Err(error)) => break Some(error),
                    Poll::Pending => thread::yield_now(),
                }
                if started.elapsed() > Duration::from_secs(10) {
                    break None;
                }
            };
            stop.store(true, Ordering::Release);
            let transmitted = match producer.join() {
                Ok(count) => count,
                Err(error) => resume_unwind(error),
            };
            assert_eq!(fault, Some(8));
            assert_eq!(transmitted, TOTAL);
            assert!(received.len() <= TOTAL && received.len() >= TOTAL - 38);
            assert!(
                received
                    .iter()
                    .enumerate()
                    .all(|(index, byte)| *byte == index.to_le_bytes()[0])
            );
        });
        let mut polled = false;
        assert_eq!(
            io::fill_rx(&mut writer, &errors, 32, || {
                polled = true;
                None
            }),
            0
        );
        assert!(!polled, "no input after the terminal fault");
    }
}
