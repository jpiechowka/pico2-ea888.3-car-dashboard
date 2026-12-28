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
//! BLE state/fault log identity, maximum-width epochs and protected fault retention.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
extern crate alloc;

#[cfg(test)]
mod tests {
    //! Exercise state transitions and sticky faults at maximum epoch width.
    use dashboard_core::ble::link::{LinkFault, LinkState, log_transition};
    use dashboard_core::ble::{elm, session};
    use dashboard_core::logging::{LOG_ENTRIES, Level, LogStore};
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

    use super::alloc::collections::BTreeSet;
    use super::checks::{Checked as _, check, check_eq};
    /// Every currently supported link state, including disabled, synthetic and terminal states.
    const STATES: [LinkState; 11] = [
        LinkState::Disabled,
        LinkState::Starting,
        LinkState::Connecting,
        LinkState::Securing,
        LinkState::Discovering,
        LinkState::Identifying,
        LinkState::AdapterReady,
        LinkState::SyntheticReady,
        LinkState::Backoff,
        LinkState::Maintenance,
        LinkState::Fault,
    ];
    /// Returns no-fault plus every direct/session/parser failure used to check unique bounded log labels.
    fn faults() -> Vec<Option<LinkFault>> {
        use session::Error as SessionError;
        let mut faults = vec![
            None,
            Some(LinkFault::Configuration),
            Some(LinkFault::Security),
            Some(LinkFault::Discovery),
            Some(LinkFault::Transport),
            Some(LinkFault::NotificationLoss),
            Some(LinkFault::Timeout),
            Some(LinkFault::Clock),
            Some(LinkFault::Exhausted),
        ];
        faults.extend(
            [
                SessionError::Disconnected,
                SessionError::Epoch,
                SessionError::Busy,
                SessionError::Unqualified,
                SessionError::Initialization,
                SessionError::Token,
                SessionError::NotificationLoss,
                SessionError::Length,
                SessionError::Overflow,
                SessionError::Clock,
                SessionError::Timeout,
                SessionError::Exhausted,
                SessionError::Unexpected,
                SessionError::Reply,
            ]
            .map(|failure| Some(LinkFault::Protocol(failure))),
        );
        faults.extend(
            [
                elm::Error::Overflow,
                elm::Error::Ascii,
                elm::Error::Frame,
                elm::Error::Sequence,
                elm::Error::Foreign,
                elm::Error::Incomplete,
            ]
            .map(|failure| Some(LinkFault::Protocol(SessionError::Parse(failure)))),
        );
        faults
    }
    /// Every state/reason pair retains a complete epoch and distinct identifiers without truncating the real log entry.
    ///
    /// # Errors
    /// Returns an error on a truncated transition or a missing generation at maximum field width.
    #[test]
    fn every_ble_transition_keeps_complete_epoch_state_and_reason_in_the_real_log_bound() -> Result<(), String> {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        let mut state_codes = BTreeSet::new();
        for state in STATES {
            let mut fault_codes = BTreeSet::new();
            for fault in faults() {
                for epoch in [u64::MAX, 0] {
                    log_transition(&store, 123, state, fault, epoch);
                    let window = store.window(None).checked()?;
                    let entry = &window.entries.last().checked()?.entry;
                    check!(!entry.message.truncated(), "{state:?}/{fault:?}/{epoch}");
                    check_eq!(entry.timestamp_ms, 123);
                    let fields: Vec<_> = entry.message.as_str().split(' ').collect();
                    check_eq!(fields.len(), 4, "one bounded event, epoch, state and reason");
                    let [tag, correlation, state_label, fault_label] = <[&str; 4]>::try_from(fields).checked()?;
                    check_eq!(tag, "BLE");
                    check_eq!(correlation, epoch.to_string(), "correlation identity must be complete");
                    check!(!state_label.is_empty());
                    check!(!fault_label.is_empty());
                    if epoch == 0 {
                        check!(
                            fault_codes.insert(fault_label.to_owned()),
                            "distinct failure reasons must survive"
                        );
                        if fault.is_none() {
                            check!(
                                state_codes.insert(state_label.to_owned()),
                                "distinct states must survive"
                            );
                        }
                    }
                }
            }
        }
        check_eq!(store.counters().truncated, 0);
        Ok(())
    }
    /// Info reconnect events can evict ordinary history but cannot replace any retained BLE fault entry.
    ///
    /// # Errors
    /// Returns an error on a protected BLE failure displaced by routine activity.
    #[test]
    fn ble_failures_remain_in_the_fault_slot_after_normal_reconnect_and_info_eviction() -> Result<(), String> {
        for fault in faults().into_iter().flatten() {
            let store = LogStore::<CriticalSectionRawMutex>::new();
            log_transition(&store, 77, LinkState::Backoff, Some(fault), u64::MAX);
            let retained = store.fault().ok_or("BLE failure must populate the protected slot")?;
            check_eq!(retained.level, Level::Fault);
            check_eq!(retained.timestamp_ms, 77);
            for n in 0..=LOG_ENTRIES {
                log_transition(
                    &store,
                    u64::try_from(n).checked()?.strict_add(78),
                    LinkState::Connecting,
                    None,
                    u64::MAX,
                );
            }
            check_eq!(store.fault(), Some(retained));
            check_eq!(store.counters().fault_replacements, 0);
            check_eq!(
                store.window(None).checked()?.entries.last().checked()?.entry.level,
                Level::Info
            );
        }
        Ok(())
    }
    /// Normal transitions stay informational; terminal Fault retains a fault entry even without a detailed reason.
    ///
    /// # Errors
    /// Returns an error on a severity inconsistent with the terminal state.
    #[test]
    fn ordinary_states_are_info_but_terminal_fault_without_detail_is_retained() -> Result<(), String> {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        for state in STATES.into_iter().filter(|state| *state != LinkState::Fault) {
            log_transition(&store, 1, state, None, 0);
            check!(store.fault().is_none(), "ordinary {state:?} is not a failure");
        }
        log_transition(&store, 2, LinkState::Fault, None, 0);
        check_eq!(store.fault().checked()?.level, Level::Fault);
        Ok(())
    }
}
