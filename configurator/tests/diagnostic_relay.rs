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
//! Optional relay privacy, bounded admission and unsettled-generation ownership regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Optional relay privacy, bounded admission and unsettled-generation ownership regressions.
    use dashboard_configurator::diagnostic_relay::*;
    use dashboard_configurator::events::*;
    use dashboard_configurator::workspace::Workspace;
    use dashboard_helper_protocol::diagnostics::Response as diagnostics_Response;

    use super::fixture_checks::{Checked as _, check, check_eq};
    /// Returns a warning containing private local text so wire omission can be asserted explicitly.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn event() -> Result<Event, String> {
        let mut store = EventStore::default();
        let result = store
            .record(EventInput {
                category: Category::Storage,
                severity: Severity::Warn,
                code: "storage.failed",
                subject: Some("private subject"),
                message: "secret raw user text",
                elapsed_ms: 7,
                wall_clock_ms: None,
            })
            .checked()?;
        Ok(store.get(result.seq).checked()?.clone())
    }
    #[test]
    /// Only opted-in metadata is dispatched, and uncertain old delivery never replays into a new connection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn opt_in_context_omits_text_and_never_retries_uncertain_delivery() -> Result<(), String> {
        let mut queue = Queue::default();
        let event = event()?;
        queue.offer(&event, 9, Workspace::Diagnostics, 0);
        check!(queue.begin().is_none());
        check!(queue.synchronize(Some(1), true));
        queue.offer(&event, 9, Workspace::Diagnostics, 0);
        let (lease, bytes) = queue.begin().checked()?;
        let text = String::from_utf8(bytes).checked()?;
        check!(!text.contains("secret"));
        check!(!text.contains("private"));
        check!(text.contains("storage.failed"));
        check!(queue.begin().is_none());
        check!(queue.synchronize(Some(2), true));
        queue.offer(&event, 10, Workspace::Views, 1);
        check!(queue.begin().is_none());
        check!(!queue.settle(lease, None));
        check_eq!(queue.dropped(), 1);
        check_eq!(queue.queued(), 1);
        check!(queue.begin().is_some());

        Ok(())
    }
    #[test]
    /// Rolling rate and queue capacity stay bounded; disconnect discards unsent context.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn flood_is_bounded_and_disconnect_clears_queued_context() -> Result<(), String> {
        let mut queue = Queue::default();
        check!(queue.synchronize(Some(1), true));
        let event = event()?;
        for n in 0..100 {
            queue.offer(&event, 1, Workspace::Views, n);
        }
        check_eq!(queue.queued(), 10);
        check_eq!(queue.dropped(), 90);
        for n in 0..100 {
            queue.offer(&event, 1, Workspace::Views, 1000 + n);
        }
        check_eq!(queue.queued(), QUEUE_EVENTS);
        check!(queue.synchronize(None, true));
        check_eq!(queue.queued(), 0);
        check!(queue.begin().is_none());

        Ok(())
    }

    #[test]
    /// Enable toggles preserve unsettled ownership and old acknowledgment cannot report new-generation success.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn toggle_retains_lease_and_old_ack_cannot_update_new_session_status() -> Result<(), String> {
        let mut queue = Queue::default();
        check!(queue.synchronize(Some(1), true));
        queue.offer(&event()?, 1, Workspace::Views, 0);
        let (lease, _) = queue.begin().checked()?;
        check!(queue.synchronize(Some(1), false));
        check!(queue.synchronize(Some(1), true));
        queue.offer(&event()?, 2, Workspace::Views, 1);
        check!(queue.begin().is_none());
        let ack = diagnostics_Response {
            version: 1,
            admitted: 1,
            dropped: 0,
        };
        check!(!queue.settle(lease, Some(ack)));
        check_eq!(queue.admitted(), 1);
        check!(queue.begin().is_some());

        Ok(())
    }
}
