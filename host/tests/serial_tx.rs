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
//! Owned serial TX pump completion/cancellation boundaries without real UART traffic.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use dashboard_host_validation::diagnostics::serial_tx::{Completion, Error, Pump, Work};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns success if every tested payload and chunk width queues each byte once and reports Sent only
    /// after flush and observed wire idle.
    ///
    /// # Errors
    /// An accepted prefix differed from the payload or completion preceded flush and wire idle.
    #[test]
    fn every_partial_write_is_exactly_once_and_completion_requires_flush_and_wire_idle() -> Result<(), String> {
        for length in 1..=24 {
            for width in 1..=length {
                let mut tx = Pump::new();
                let input: Vec<_> = (0..u8::try_from(length).checked()?).collect();
                tx.start(7_i32, &input, 0).checked()?;
                let mut sent = Vec::new();
                while let Work::Write(bytes) = tx.work(1).checked()? {
                    let n = bytes.len().min(width);
                    check!(n > 0, "queued suffix must advance");
                    sent.extend_from_slice(bytes.get(..n).checked()?);
                    tx.wrote(n, 1).checked()?;
                }
                check_eq!(sent, input);
                check_eq!(tx.work(2), Ok(Work::Flush));
                check_eq!(tx.wire_idle(2), Err(Error::Phase));
                tx.flushed(2).checked()?;
                for now in 3..=100 {
                    check_eq!(tx.work(now), Ok(Work::WaitIdle));
                }
                check_eq!(tx.wire_idle(100), Ok(Completion::Sent(7_i32)));
                check_eq!(tx.work(100), Ok(Work::Idle));
                check_eq!(tx.wire_idle(100), Err(Error::Phase));
            }
        }
        Ok(())
    }

    /// Returns success if rejected lengths and overlapping starts preserve the active token and payload
    /// through completion.
    ///
    /// # Errors
    /// A rejected start disturbed the existing transfer or replaced its token.
    #[test]
    fn invalid_lengths_and_overlapping_starts_preserve_the_original_transfer() -> Result<(), String> {
        let mut tx = Pump::new();
        for data in [&[][..], &[0; 25][..]] {
            check_eq!(tx.start(1_i32, data, 0), Err(Error::Length));
        }
        tx.start(3_i32, &[1, 2, 3], 0).checked()?;
        check_eq!(tx.start(4_i32, &[9], 50), Err(Error::Busy));
        check_eq!(tx.work(0), Ok(Work::Write(&[1, 2, 3])));
        tx.wrote(3, 1).checked()?;
        tx.flushed(2).checked()?;
        check_eq!(tx.wire_idle(3), Ok(Completion::Sent(3_i32)));
        Ok(())
    }

    /// Returns success if abort at every prefix stops writes, drains and flushes accepted bytes and
    /// releases the pump without reporting Sent.
    ///
    /// # Errors
    /// Cancellation queued further bytes, skipped draining or produced a sent acknowledgment.
    #[test]
    fn aborted_transfer_drains_queued_bytes_without_sending_the_remainder_or_acknowledging() -> Result<(), String> {
        for written in 0..=14 {
            let mut tx = Pump::new();
            tx.start(5_i32, &[0xA5; 14], 0).checked()?;
            if written > 0 {
                tx.wrote(written, 1).checked()?;
            }
            tx.abort(2).checked()?;
            check_eq!(tx.work(2), Ok(Work::Flush));
            tx.abort(3).checked()?;
            tx.flushed(4).checked()?;
            tx.abort(5).checked()?;
            check_eq!(tx.work(5), Ok(Work::WaitIdle));
            check_eq!(tx.wire_idle(6), Ok(Completion::Aborted));
            tx.start(6_i32, &[9], 7).checked()?;
            check_eq!(tx.work(7), Ok(Work::Write(&[9])));
        }
        Ok(())
    }

    /// Returns success if invalid byte counts, timeout and reversed time quarantine the pump against
    /// subsequent operations.
    ///
    /// # Errors
    /// An invalid count or clock failure left the transmit pump usable.
    #[test]
    fn clock_timeout_zero_and_impossible_write_counts_quarantine_the_port() -> Result<(), String> {
        for invalid in [0, 15, usize::MAX] {
            let mut tx = Pump::new();
            tx.start(1_i32, &[0; 14], 0).checked()?;
            check_eq!(tx.wrote(invalid, 1), Err(Error::WriteCount));
            check_eq!(tx.start(2_i32, &[1], 2), Err(Error::Quarantined));
            check_eq!(tx.work(2), Err(Error::Quarantined));
        }
        let mut tx = Pump::new();
        tx.start(1_i32, &[0; 14], 0).checked()?;
        tx.abort(90).checked()?;
        check_eq!(tx.work(101), Err(Error::Timeout));
        check_eq!(tx.abort(102), Err(Error::Quarantined));
        let mut regressed = Pump::new();
        regressed.start(1_i32, &[0; 14], 10).checked()?;
        check_eq!(regressed.work(9), Err(Error::Clock));
        check_eq!(regressed.start(2_i32, &[1], 20), Err(Error::Quarantined));
        Ok(())
    }

    /// Returns success if elapsed time preserves the inclusive 100 ms deadline near `u64::MAX` without
    /// overflow.
    ///
    /// # Errors
    /// A valid inclusive deadline near the clock limit failed to complete.
    #[test]
    fn near_maximum_time_uses_elapsed_duration_without_overflow() -> Result<(), String> {
        let mut tx = Pump::new();
        tx.start(1_i32, &[42], u64::MAX - 100).checked()?;
        tx.wrote(1, u64::MAX - 99).checked()?;
        tx.flushed(u64::MAX - 99).checked()?;
        check_eq!(tx.wire_idle(u64::MAX), Ok(Completion::Sent(1_i32)));
        Ok(())
    }
}
