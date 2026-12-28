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
//! Poll-work and completion-rate regressions with deterministic synthetic clocks.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod support;
#[cfg(test)]
mod tests {
    //! Verify polling, elapsed work and completion-rate accounting on the host.
    use core::cell::Cell;
    use core::future::poll_fn;
    use core::marker::PhantomPinned;
    use core::pin::{Pin, pin};
    use core::ptr;
    use core::task::{Context, Poll, Waker};

    use dashboard_core::display::telemetry::{CompletionRate, TelemetryError};
    use dashboard_core::task_work::{WorkWindow, measure};

    /// Returns unit after checking the wrapper retains one large !Unpin future at
    /// a stable address across polls.
    ///
    /// # Panics
    /// Panics on storage duplication or pinning drift.
    #[test]
    fn measuring_large_pinned_futures_does_not_duplicate_their_storage() {
        /// Large immovable task fixture that remembers its first polled address.
        struct LargeFuture {
            /// Payload forcing wrapper-size regressions to be observable.
            data: [u8; 4096],
            /// First polled address, zero before any poll.
            address: Cell<usize>,
            /// Prevents automatic Unpin so projection must preserve pinning.
            _pinned: PhantomPinned,
        }
        impl Future for LargeFuture {
            /// Last payload byte, returned after the second poll.
            type Output = u8;

            /// Return Pending once, then the last byte. The caller manually repolls.
            ///
            /// # Panics
            /// Panics if the second poll moved this pinned payload.
            fn poll(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<u8> {
                let this = self.as_ref().get_ref();
                let address = ptr::from_ref(this).addr();
                let previous = this.address.replace(address);
                if previous == 0 {
                    Poll::Pending
                } else {
                    assert_eq!(previous, address, "immovable payload moved after Pending");
                    Poll::Ready(this.data[4095])
                }
            }
        }
        let wrapper = measure(
            LargeFuture {
                data: [7; 4096],
                address: Cell::new(0),
                _pinned: PhantomPinned,
            },
            || 0,
            |_, _| {},
        );
        assert!(size_of_val(&wrapper) <= size_of::<LargeFuture>() + 32);
        let mut measured = pin!(wrapper);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(measured.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(measured.as_mut().poll(&mut cx), Poll::Ready(7_u8));
    }

    /// Returns unit after a pending/ready sequence preserves the inner error exactly.
    ///
    /// # Panics
    /// Panics if measurement rewrites the result or scheduler gap affects completion.
    #[test]
    fn polling_preserves_errors() {
        let clock = Cell::new(0_u64);
        let mut polls = 0_u8;
        let work = poll_fn(|_| {
            polls += 1;
            clock.set(clock.get() + if polls == 1 { 100 } else { 200 });
            if polls == 1 {
                Poll::Pending
            } else {
                Poll::Ready(Err::<(), _>("peer left"))
            }
        });
        let mut measured = pin!(measure(work, || clock.get(), |_, _| {}));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(measured.as_mut().poll(&mut cx).is_pending());
        clock.set(1_000_100);
        assert_eq!(measured.as_mut().poll(&mut cx), Poll::Ready(Err("peer left")));
    }

    /// Returns unit after checking recorded spans exclude suspension and final drop
    /// time, while including each actual poll.
    ///
    /// # Panics
    /// Panics if polling loses or duplicates a span.
    #[test]
    fn poll_observer_records_only_running_spans() {
        let clock = Cell::new(0_u64);
        let mut spans = Vec::new();
        {
            let mut polls = 0_u8;
            let work = poll_fn(|_| {
                polls += 1;
                clock.set(clock.get() + if polls == 1 { 100 } else { 200 });
                if polls == 1 { Poll::Pending } else { Poll::Ready(7_u8) }
            });
            let mut measured = pin!(measure(work, || clock.get(), |start, end| spans.push((start, end))));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(measured.as_mut().poll(&mut cx).is_pending());
            clock.set(1_000_100);
            assert_eq!(measured.as_mut().poll(&mut cx), Poll::Ready(7_u8));
        }
        assert_eq!(spans, [(0, 100), (1_000_100, 1_000_300)]);
        {
            let mut measured = pin!(measure(
                poll_fn(|_| {
                    clock.set(clock.get() + 50);
                    Poll::<()>::Pending
                }),
                || clock.get(),
                |start, end| spans.push((start, end)),
            ));
            assert!(
                measured
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            clock.set(9_000_000);
        }
        assert_eq!(spans, [(0, 100), (1_000_100, 1_000_300), (1_000_300, 1_000_350)]);
    }

    /// Returns unit after checking elapsed-time weighting, zero-work windows, future
    /// timestamps and expiry.
    ///
    /// # Panics
    /// Panics if idle becomes unavailable or stale data survives.
    #[test]
    fn work_percentage_uses_actual_window_and_excludes_idle() {
        let mut load = WorkWindow::new();
        load.record(0, 100_000);
        assert_eq!(load.percent_tenths(999_999), None);
        load.record(900_000, 1_000_000);
        assert_eq!(load.percent_tenths(1_000_000), Some(200));
        load.record(2_000_000, 3_000_000);
        assert_eq!(load.percent_tenths(3_000_000), Some(500));
        load.record(4_000_000, 4_000_000);
        assert_eq!(load.percent_tenths(4_000_000), Some(0));
        assert_eq!(load.percent_tenths(6_000_001), None);
        assert_eq!(load.percent_tenths(3_999_999), None);
    }

    /// Returns unit after overlap, reversal and overflow invalidate work without
    /// fabricating zero, and fresh windows recover.
    ///
    /// # Panics
    /// Panics if a discarded span contributes to a later window.
    #[test]
    fn invalid_work_spans_invalidate_then_recover_without_fake_zero_load() {
        for (start, end) in [(999_999, 1_000_001), (2_000_000, 1_999_999)] {
            let mut load = WorkWindow::new();
            load.record(0, 1_000_000);
            assert_eq!(load.percent_tenths(1_000_000), Some(1000));
            load.record(start, end);
            assert_eq!(load.percent_tenths(2_000_000), None);
            load.record(3_000_000, 3_100_000);
            load.record(3_900_000, 4_000_000);
            assert_eq!(load.percent_tenths(4_000_000), Some(200));
        }
        let mut load = WorkWindow::new();
        load.record(0, u64::MAX);
        assert_eq!(load.percent_tenths(u64::MAX), None);
    }

    /// Returns unit after checking count wrap, variable intervals, idle, rejected
    /// clock/count reset and resumed baselines.
    ///
    /// # Errors
    /// Reports an incorrect rate, unexpected rejection or missing complete window.
    #[test]
    fn probe_frame_rate_accounts_for_idle_variable_windows_and_counter_wrap() -> Result<(), String> {
        use super::support::{Checked as _, check, check_eq};
        let mut rate = CompletionRate::new(500_000, u32::MAX - 9);
        check_eq!(rate.sample(500_000, u32::MAX - 9).checked()?, None);
        check_eq!(rate.sample(1_499_999, 9).checked()?, None);
        let first = rate.sample(1_500_000, 10).checked()?.checked()?;
        check_eq!((first.current, first.average), (20.0, 20.0));
        let delayed = rate.sample(3_500_000, 30).checked()?.checked()?;
        check_eq!(delayed.current.to_bits(), 10.0_f32.to_bits());
        check!((delayed.average - 40.0 / 3.0).abs() < 0.00001);
        let idle = rate.sample(4_500_000, 30).checked()?.checked()?;
        check_eq!((idle.current, idle.average), (0.0, 10.0));
        check_eq!(rate.sample(4_499_999, 30), Err(TelemetryError::Clock));
        check_eq!(rate.sample(5_500_000, 29), Err(TelemetryError::Counter));
        let resumed = rate.sample(5_500_000, 50).checked()?.checked()?;
        check_eq!((resumed.current, resumed.average), (20.0, 12.0));
        Ok(())
    }
}
