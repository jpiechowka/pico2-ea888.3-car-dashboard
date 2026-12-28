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
//! Actual shared UI authority tests; synthetic advertisements never open hardware.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Verify that only a fresh confirmed gesture on the collector image creates a collection request.
    use dashboard_core::discovery::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a fresh synthetic peer at 10 ms after boot in an idle collector or ordinary image.
    /// `enabled` selects collector and identity capabilities together; false keeps the ordinary policy.
    fn probe(enabled: bool) -> Probe {
        let mut scanner = Probe::new();
        scanner.state_mut().collection_enabled = enabled;
        scanner.state_mut().identity_mode = enabled;
        scanner.state_mut().phase = RadioPhase::Scanning;
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            b"\x05\x09Test",
            10,
        ));
        scanner
    }

    /// Marks the exact current prompt as transferred at `at_ms`; never creates a radio request.
    /// `scanner` is the live model with that prompt; the prompt must already exist.
    ///
    /// # Errors
    /// Returns an error for a missing prompt identity before presentation.
    fn presented(
        scanner: &mut Probe,
        at_ms: u64,
    ) -> Result<(), String> {
        scanner.collection_presented(scanner.collection_prompt_id().checked()?, at_ms);
        Ok(())
    }

    /// Ordinary images cannot offer collection; collector Inspect still uses the adapter-only action.
    ///
    /// # Errors
    /// Returns an error for collection without a collector image, completed prompt and separate fresh click.
    #[test]
    fn collection_requires_image_and_separate_local_confirmation() -> Result<(), String> {
        let mut ordinary = probe(false);
        check!(ordinary.input(Input::Collect, 20).is_none());
        check_eq!(ordinary.state().screen, Screen::List);
        check!(matches!(
            ordinary.input(Input::Click, 21).checked()?.action,
            Action::Inspect(_)
        ));
        let mut scanner = probe(true);
        check!(scanner.input(Input::Collect, 20).is_none());
        check_eq!(scanner.state().request, Request::INITIAL);
        check_eq!(scanner.state().screen, Screen::CollectionConfirm);
        check!(scanner.input(Input::Collect, 21).is_none());
        check_eq!(scanner.state().request, Request::INITIAL);
        check!(
            scanner.input(Input::Click, 21).is_none(),
            "queued click before a rendered prompt"
        );
        presented(&mut scanner, 22)?;
        check!(!scanner.collection_click_allowed(21));
        check!(!scanner.collection_click_allowed(22));
        check!(
            scanner.input_observed(Input::Click, 21, 23).is_none(),
            "backlogged old click after presentation"
        );
        check!(
            scanner.input_observed(Input::Click, 24, 23).is_none(),
            "future timestamp"
        );
        check!(matches!(
            scanner.input(Input::Click, 23).checked()?.action,
            Action::Collect(_)
        ));
        check!(scanner.collection_confirmation().is_none());
        check_eq!(scanner.state().phase, RadioPhase::Stopping);
        Ok(())
    }

    /// Expiry equality, backwards clock, generation/peer changes and stale advertisements revoke consent.
    ///
    /// # Errors
    /// Returns an error for stale authorization after expiry or a changed peer, generation, clock or radio phase.
    #[test]
    fn confirmation_never_survives_changed_context_or_invalid_time() -> Result<(), String> {
        for case in 0_u8..6 {
            let mut scanner = probe(true);
            check!(scanner.input(Input::Collect, 20).is_none());
            presented(&mut scanner, 20)?;
            let now = match case {
                0 => 15_020,
                1 => 19,
                2 => {
                    scanner.state_mut().request.revision = scanner.state().request.revision.checked_add(1).checked()?;
                    21
                }
                3 => {
                    scanner.state_mut().selected = 1;
                    21
                }
                4 => 30_011,
                _ => {
                    scanner.state_mut().phase = RadioPhase::Fault;
                    21
                }
            };
            check!(scanner.input(Input::Click, now).is_none(), "case{case}");
            check!(!matches!(scanner.state().request.action, Action::Collect(_)));
            check!(scanner.collection_confirmation().is_none());
        }
        let mut scanner = probe(true);
        check!(scanner.input(Input::Collect, 9).is_none());
        check!(scanner.collection_confirmation().is_none());
        Ok(())
    }

    /// Timer expiry must consume clicks even before an expired/replacement frame can reach the panel.
    ///
    /// # Errors
    /// Returns an error for a stale click that triggers inspection before leaving the expired prompt.
    #[test]
    fn expired_visible_prompt_never_falls_through_to_inspect() -> Result<(), String> {
        let mut scanner = probe(true);
        check!(scanner.input(Input::Collect, 20).is_none());
        presented(&mut scanner, 21)?;
        let request = scanner.state().request;
        scanner.expire_collection(15_020);
        check!(scanner.collection_confirmation().is_none());
        check_eq!(scanner.state().screen, Screen::CollectionConfirm);
        check!(scanner.input_observed(Input::Click, 15_021, 15_022).is_none());
        check!(scanner.input(Input::Click, 15_023).is_none());
        check_eq!(scanner.state().request, request);
        check!(scanner.input(Input::Back, 15_024).is_none());
        check_eq!(scanner.state().screen, Screen::List);
        check!(matches!(
            scanner.input(Input::Click, 15_025).checked()?.action,
            Action::Inspect(_)
        ));
        Ok(())
    }

    /// Navigation, capture entry and recovery invalidate the pending confirmation without collection.
    ///
    /// # Errors
    /// Returns an error for retained consent or an unintended collection after navigation.
    #[test]
    fn navigation_and_recovery_cancel_collection_consent() -> Result<(), String> {
        for input in [
            Input::Back,
            Input::Rotate(1),
            Input::Details,
            Input::DismissCollection,
            Input::Recover,
        ] {
            let mut scanner = probe(true);
            check!(scanner.input(Input::Collect, 20).is_none());
            let result = scanner.input(input, 21);
            check!(!result.is_some_and(|request| matches!(request.action, Action::Collect(_))));
            check!(scanner.collection_confirmation().is_none());
            check!(scanner.state().screen != Screen::CollectionConfirm);
        }
        Ok(())
    }

    /// Busy operations and counter exhaustion cannot mint a collection generation.
    ///
    /// # Errors
    /// Returns an error for collection while busy or reuse of an exhausted generation.
    #[test]
    fn busy_and_exhausted_generation_reject_collection() -> Result<(), String> {
        for phase in [
            RadioPhase::Starting,
            RadioPhase::Stopping,
            RadioPhase::Connecting,
            RadioPhase::Discovering,
            RadioPhase::Disconnecting,
            RadioPhase::Fault,
        ] {
            let mut scanner = probe(true);
            scanner.state_mut().phase = phase;
            check!(scanner.input(Input::Collect, 20).is_none());
            check!(scanner.collection_confirmation().is_none());
        }
        let mut scanner = probe(true);
        scanner.state_mut().request.revision = u32::MAX;
        check!(scanner.input(Input::Collect, 20).is_none());
        presented(&mut scanner, 20)?;
        check!(scanner.input(Input::Click, 21).is_none());
        check_eq!(scanner.state().phase, RadioPhase::Fault);
        check!(!matches!(scanner.state().request.action, Action::Collect(_)));
        Ok(())
    }

    /// A completed old frame cannot grant consent to a new same-peer prompt; cancellation preserves evidence ownership.
    ///
    /// # Errors
    /// Returns an error if an old frame is accepted or cancellation loses the active evidence generation.
    #[test]
    fn prompt_completion_identity_and_active_cancel_are_not_generation_replacements() -> Result<(), String> {
        let mut scanner = probe(true);
        check!(scanner.input(Input::Collect, 20).is_none());
        let old = scanner.collection_prompt_id().checked()?;
        check!(scanner.input(Input::Back, 21).is_none());
        check!(scanner.input(Input::Collect, 22).is_none());
        scanner.collection_presented(old, 23);
        check!(scanner.input(Input::Click, 24).is_none());
        presented(&mut scanner, 25)?;
        let request = scanner.input(Input::Click, 26).checked()?;
        check!(scanner.input(Input::Back, 27).is_none());
        check_eq!(scanner.state().request, request);
        check!(scanner.cancel_collection());
        check_eq!(scanner.state().phase, RadioPhase::Disconnecting);
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.event(Event::Complete {
            revision: request.revision,
            limited: false,
        });
        check!(
            !scanner.state().inspection.complete,
            "queued completion cannot undo cancellation"
        );
        check!(scanner.input(Input::Click, 28).is_none());
        scanner.event(Event::State {
            revision: request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        check_eq!(scanner.input(Input::Back, 29).checked()?.action, Action::Scan(true));
        check!(!scanner.cancel_collection());
        Ok(())
    }
}
