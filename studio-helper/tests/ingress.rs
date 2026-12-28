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
//! Process-output overflow must not block job cancellation or lose loss accounting.
/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_helper_protocol::{Error, JobId, OperationKind, ProbeStage, SessionId, Source, StageId};
    use studio_helper::jobs::JobStore;
    use studio_helper::jobs::ingress::{LogLoss, PROCESS_LOG_CAPACITY, process_log_channel};
    use studio_helper::jobs::logs::LogInput;

    use super::checks::{Checked as _, check, check_eq};
    #[test]
    /// Assert queue saturation counts dropped bytes, leaves control cancellation usable,
    /// resets drained loss deltas and distinguishes an empty queue from a closed receiver.
    ///
    /// # Errors
    /// Return an error for fixture failure or queue, loss-accounting or cancellation drift.
    fn process_channel_bounds_logs_without_blocking_control() -> Result<(), String> {
        let (tx, rx) = process_log_channel();
        let log = LogInput {
            stage: StageId::Probe(ProbeStage::DeviceDetection),
            source: Source::Stdout,
            text: "safe".into(),
            progress: false,
        };
        for _ in 0..PROCESS_LOG_CAPACITY {
            check!(tx.try_send(log.clone()).checked()?);
        }
        for _ in 0_u32..1000 {
            check!(!tx.try_send(log.clone()).checked()?);
        }
        let mut store = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        check_eq!(
            store
                .start(id.clone(), OperationKind::DeviceScan, None)
                .checked()?
                .job_id,
            id
        );
        store.cancel(&id).checked()?;
        check!(store.summaries().first().checked()?.cancel_requested);
        let loss = rx.take_loss();
        check_eq!(
            loss,
            LogLoss {
                chunks: 1000,
                bytes: 4000,
                counter_overflow: false
            }
        );
        store.account_log_loss(&id, loss).checked()?;
        check_eq!(store.summaries().first().checked()?.output_dropped_bytes, 4000);
        check_eq!(rx.take_loss(), LogLoss::default());
        for _ in 0..PROCESS_LOG_CAPACITY {
            check_eq!(rx.try_recv().checked()?, Some(log.clone()));
        }
        check_eq!(rx.try_recv().checked()?, None);
        drop(rx);
        check_eq!(tx.try_send(log), Err(Error::Closed));
        Ok(())
    }
}
