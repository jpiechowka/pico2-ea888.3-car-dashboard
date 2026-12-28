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
//! Capture UI gestures and affine operation fences across cancellation, recovery, timeout and generation exhaustion.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Track slot selection, revision-bound requests and delayed completions through button gestures and recovery.
    use dashboard_core::discovery::capture_ui::*;
    use dashboard_core::discovery::names::SavedIdentity;
    use dashboard_core::discovery::{Payload, Peer};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a named random-address fixture repeating `byte` in all address positions; no stable-address admission is
    /// implied.
    fn identity(byte: u8) -> SavedIdentity {
        SavedIdentity {
            peer: Peer {
                address: [byte; 6],
                random: true,
            },
            name: Payload::new(b"Saved device"),
        }
    }

    /// Returns save-ready live context for revision 7.
    const fn context() -> Context {
        Context {
            save: SaveAvailability::Ready,
            revision: 7,
        }
    }
    /// Opens `ui` with a two-second X hold and completes its directory refresh with `slots` and no identities.
    /// Consumes the release at 2001 ms.
    ///
    /// # Errors
    /// Returns an error for incorrect hold recognition, missing refresh or failed directory admission.
    fn open(
        ui: &mut CaptureUi,
        slots: [Slot; 4],
    ) -> Result<(), String> {
        check_eq!(ui.input(Input::XDown, 0, context()), None);
        let Action::Refresh { id } = ui.tick(2000).checked()? else {
            return Err("expected a directory refresh".into());
        };
        check!(ui.complete(id, Completion::listed(slots, [None; 4])));
        check_eq!(ui.input(Input::XUp, 2001, context()), None);
        Ok(())
    }

    /// Hold opens slots once; a short X action occurs on release, and signed extreme turns wrap within four slots.
    ///
    /// # Errors
    /// Returns an error for an early or duplicate action, a missing refresh or incorrect wraparound.
    #[test]
    fn hold_opens_slots_once_and_short_x_only_fires_on_release() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        check_eq!(ui.input(Input::XDown, 10, context()), None);
        check_eq!(ui.tick(2009), None);
        check_eq!(ui.input(Input::XUp, 2009, context()), Some(Action::LiveDetails));
        open(&mut ui, [Slot::Empty; 4])?;
        check!(matches!(ui.screen(), Screen::Slots));
        check_eq!(ui.tick(6000), None);
        check_eq!(ui.input(Input::Turn(-1), 6001, context()), None);
        check_eq!(ui.selected(), 3);
        check_eq!(ui.input(Input::Turn(i16::MIN), 6002, context()), None);
        check_eq!(ui.selected(), 3);
        Ok(())
    }

    /// Overwrite confirmation is fenced to the live revision, and only its exact pending operation can publish the new
    /// generation.
    ///
    /// # Errors
    /// Returns an error for stale authorization, acceptance of the wrong completion or a missing saved generation.
    #[test]
    fn save_requires_current_revision_and_explicit_overwrite_then_stale_results_fail() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        open(&mut ui, [Slot::Saved { generation: 9 }; 4])?;
        check_eq!(ui.input(Input::XDown, 2100, context()), None);
        check_eq!(ui.input(Input::XUp, 2200, context()), None);
        check!(matches!(ui.screen(), Screen::ConfirmOverwrite));
        let changed = Context {
            revision: 8,
            ..context()
        };
        check_eq!(ui.input(Input::Click, 2201, changed), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Changed));
        check_eq!(ui.input(Input::Back, 2202, context()), None);
        check_eq!(ui.input(Input::XDown, 2300, context()), None);
        check_eq!(ui.input(Input::XUp, 2400, context()), None);
        let Action::Save {
            id,
            slot,
            revision,
            overwrite,
        } = ui.input(Input::Click, 2401, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        check_eq!((slot, revision, overwrite), (0, 7, true));
        check!(!ui.complete(id.checked_add(1).checked()?, Completion::saved(10, identity(1))));
        check!(ui.complete(id, Completion::saved(10, identity(1))));
        check_eq!(*ui.slots().first().checked()?, Slot::Saved { generation: 10 });
        check!(!ui.complete(id, Completion::failed(UiError::Storage)));
        Ok(())
    }

    /// Empty/no-peer/busy/timeout paths never erase; timed-out save completion updates storage identity while retaining
    /// the error screen.
    ///
    /// # Errors
    /// Returns an error for a changed error, action, pending identity or late result after timeout.
    #[test]
    fn empty_missing_busy_timeout_and_recovery_never_erase_implicitly() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        open(&mut ui, [Slot::Empty; 4])?;
        check_eq!(ui.input(Input::Click, 2100, context()), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Empty));
        check_eq!(ui.input(Input::Back, 2101, context()), None);
        let unavailable = Context {
            save: SaveAvailability::NoPeer,
            ..context()
        };
        check_eq!(ui.input(Input::XDown, 2200, unavailable), None);
        check_eq!(ui.input(Input::XUp, 2201, unavailable), None);
        check_eq!(ui.screen(), Screen::Error(UiError::NoPeer));
        check_eq!(ui.input(Input::Back, 2202, context()), None);
        check_eq!(ui.input(Input::XDown, 2300, context()), None);
        let Action::Save {
            id,
            overwrite,
            slot: 0,
            revision: 7,
        } = ui.input(Input::XUp, 2301, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        check!(!overwrite);
        check_eq!(ui.input(Input::Click, 2302, context()), None);
        check_eq!(ui.tick(2301 + OPERATION_TIMEOUT_MS), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Timeout));
        check_eq!(ui.pending(), Some(id));
        check!(ui.complete(id, Completion::saved(1, identity(1))));
        check_eq!(ui.screen(), Screen::Error(UiError::Timeout));
        check_eq!(ui.input(Input::Recover, 40_000, context()), Some(Action::Recover));
        check_eq!(ui.screen(), Screen::Live);
        check_eq!(*ui.slots().first().checked()?, Slot::Saved { generation: 1 });
        Ok(())
    }

    /// Corrupt/unsupported slots require explicit Reset; wrong completion types and navigation cannot release
    /// outstanding I/O ownership.
    ///
    /// # Errors
    /// Returns an error for a missing confirmation or loss of the pending reset before its own acknowledgement.
    #[test]
    fn damaged_or_unknown_schema_needs_erase_confirmation_and_busy_io_stays_fenced() -> Result<(), String> {
        for slot in [Slot::Corrupt, Slot::Unsupported] {
            let mut ui = CaptureUi::new();
            open(&mut ui, [slot; 4])?;
            check_eq!(ui.input(Input::XDown, 2100, context()), None);
            check_eq!(ui.input(Input::XUp, 2101, context()), None);
            check_eq!(ui.screen(), Screen::ConfirmReset);
            check_eq!(ui.input(Input::Back, 2102, context()), None);
            check_eq!(*ui.slots().first().checked()?, slot);
            check_eq!(ui.input(Input::XDown, 2200, context()), None);
            check_eq!(ui.input(Input::XUp, 2201, context()), None);
            let Action::Reset { id, slot: 0 } = ui.input(Input::Click, 2202, context()).checked()? else {
                return Err("expected a reset of the selected slot".into());
            };
            check!(!ui.complete(id, Completion::loaded(1)));
            check_eq!(ui.input(Input::Back, 2203, context()), None);
            check_eq!(ui.pending(), Some(id));
            check_eq!(ui.input(Input::Click, 2204, context()), None);
            check!(ui.complete(id, Completion::reset()));
            check_eq!(*ui.slots().first().checked()?, Slot::Empty);
        }
        let mut ui = CaptureUi::new();
        open(&mut ui, [Slot::Unavailable; 4])?;
        check_eq!(ui.input(Input::Click, 2100, context()), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Unavailable));
        Ok(())
    }

    /// Release recognizes a hold even without ticks, and overwrite confirmation expires at its fixed deadline.
    ///
    /// # Errors
    /// Returns an error for an extra action on release or acceptance of an expired overwrite.
    #[test]
    fn held_release_without_ticks_is_consumed_and_confirmation_expires() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        check_eq!(ui.input(Input::XDown, 0, context()), None);
        let Action::Refresh { id } = ui.input(Input::XUp, 2000, context()).checked()? else {
            return Err("expected a directory refresh".into());
        };
        check!(ui.complete(id, Completion::listed([Slot::Saved { generation: 1 }; 4], [None; 4])));
        check_eq!(ui.input(Input::XDown, 2100, context()), None);
        check_eq!(ui.input(Input::XUp, 2101, context()), None);
        check_eq!(ui.screen(), Screen::ConfirmOverwrite);
        check_eq!(ui.input(Input::Click, 2101 + CONFIRM_TIMEOUT_MS, context()), None);
        check_eq!(ui.screen(), Screen::Error(UiError::ConfirmationExpired));
        Ok(())
    }

    /// Expired overwrite/reset intent cannot issue I/O or consume an operation identity; a fresh confirmation can.
    ///
    /// # Errors
    /// Returns an error for stale authorization, altered slots or an unexpected request identity.
    #[test]
    fn confirmation_expiry_preserves_slots_and_requires_fresh_intent() -> Result<(), String> {
        for slot in [Slot::Saved { generation: 1 }, Slot::SavedBlocked { generation: 1 }] {
            for (at, expired) in [(10, 10_010), (10, 10_011), (u64::MAX - 10_000, u64::MAX)] {
                let mut ui = CaptureUi::new();
                named_directory(&mut ui, slot)?;
                let before = *ui.identities();
                check_eq!(ui.input(Input::XShort, at, context()), None);
                check_eq!(ui.tick(at.checked_add(9_999).checked()?), None);
                check!(matches!(ui.screen(), Screen::ConfirmOverwrite | Screen::ConfirmReset));
                check_eq!(ui.input(Input::Click, expired, context()), None);
                check_eq!(ui.pending(), None);
                check_eq!(ui.slots(), &[slot; 4]);
                check_eq!(ui.identities(), &before);
                check_eq!(ui.screen(), Screen::Error(UiError::ConfirmationExpired));
                for input in [Input::Click, Input::XShort, Input::Turn(1)] {
                    check_eq!(ui.input(input, expired, context()), None);
                    check_eq!(ui.pending(), None);
                }
                check_eq!(ui.input(Input::Back, expired, context()), None);
                check_eq!(ui.input(Input::XShort, expired, context()), None);
                let action = ui.input(Input::Click, expired, context());
                check_eq!(
                    action,
                    Some(if matches!(slot, Slot::Saved { generation: _ }) {
                        Action::Save {
                            id: 2,
                            slot: 0,
                            revision: 7,
                            overwrite: true,
                        }
                    } else {
                        Action::Reset { id: 2, slot: 0 }
                    })
                );
            }
        }
        Ok(())
    }

    /// Confirmation may be accepted just before expiry; reversed time rejects both mutations as a clock fault.
    ///
    /// # Errors
    /// Returns an error for an incorrect boundary action or mutation after a clock reversal.
    #[test]
    fn confirmation_deadline_and_clock_reversal_do_not_authorize_expired_mutation() -> Result<(), String> {
        for slot in [Slot::Saved { generation: 1 }, Slot::SavedBlocked { generation: 1 }] {
            for now in [9, 10_009] {
                let mut ui = CaptureUi::new();
                named_directory(&mut ui, slot)?;
                check_eq!(ui.input(Input::XShort, 10, context()), None);
                let result = ui.input(Input::Click, now, context());
                if now == 9 {
                    check_eq!(result, None);
                    check_eq!(ui.pending(), None);
                    check_eq!(ui.screen(), Screen::Error(UiError::Clock));
                    check_eq!(ui.slots(), &[slot; 4]);
                } else {
                    check!(matches!(
                        result,
                        Some(
                            Action::Save {
                                id: 2,
                                slot: 0,
                                revision: 7,
                                overwrite: true
                            } | Action::Reset { id: 2, slot: 0 }
                        )
                    ));
                    check_eq!(ui.pending(), Some(2));
                }
            }
        }
        Ok(())
    }

    /// Back consumes a pending X gesture so its later release cannot open slots or forward a live click.
    ///
    /// # Errors
    /// Returns an error for an unintended action or pending request after release.
    #[test]
    fn back_cancels_the_pending_x_gesture_without_opening_slots_or_forwarding_a_click() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        check_eq!(ui.input(Input::XDown, 0, context()), None);
        check_eq!(ui.input(Input::Back, 2000, context()), None);
        check_eq!(ui.screen(), Screen::Live);
        check_eq!(ui.input(Input::XUp, 2001, context()), None);
        check_eq!(ui.pending(), None);
        Ok(())
    }

    /// Abandoned completion updates its original slot; invalid generation/page counts preserve ownership and maximum
    /// page navigation wraps safely.
    ///
    /// # Errors
    /// Returns an error for slot drift, admission of an invalid completion or incorrect page wrapping.
    #[test]
    fn abandoned_results_keep_original_slot_and_reject_wrong_operation_or_empty_page_count() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        open(&mut ui, [Slot::Empty; 4])?;
        check_eq!(ui.input(Input::XDown, 2100, context()), None);
        let Action::Save {
            id,
            slot: 0,
            revision: 7,
            overwrite: _,
        } = ui.input(Input::XUp, 2101, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        check!(!ui.complete(id, Completion::saved(0, identity(1))));
        check_eq!(ui.input(Input::Back, 2102, context()), None);
        check_eq!(ui.input(Input::Turn(1), 2103, context()), None);
        check!(ui.complete(id, Completion::saved(1, identity(1))));
        check_eq!(ui.selected(), 1);
        check_eq!(
            ui.slots(),
            &[Slot::Saved { generation: 1 }, Slot::Empty, Slot::Empty, Slot::Empty]
        );
        check_eq!(ui.identities(), &[Some(identity(1)), None, None, None]);
        check_eq!(ui.input(Input::Turn(-1), 2104, context()), None);
        let Action::Load { id: load_id, slot: 0 } = ui.input(Input::Click, 2105, context()).checked()? else {
            return Err("expected a load of the selected slot".into());
        };
        check!(!ui.complete(load_id, Completion::loaded(0)));
        check_eq!(ui.pending(), Some(load_id));
        check!(ui.complete(load_id, Completion::loaded(usize::MAX)));
        check_eq!(ui.input(Input::Turn(-1), 2106, context()), None);
        check_eq!(ui.page(), usize::MAX - 1);
        check_eq!(ui.input(Input::Turn(1), 2107, context()), None);
        check_eq!(ui.page(), 0);
        Ok(())
    }

    /// Producer-debounced short/hold semantics prevent release bounce from creating an inspection or duplicate hold
    /// action.
    ///
    /// # Errors
    /// Returns an error for duplicate button actions, unexpected navigation or a missing save.
    #[test]
    fn semantic_x_uses_producer_hold_and_cannot_inspect_from_release_bounce() -> Result<(), String> {
        use dashboard_core::input_model::{DeferredButton, Gesture};
        let mut button = DeferredButton::new();
        let mut state = CaptureUi::new();
        let mut actions = Vec::new();
        for (raw, at) in [
            (false, 0),
            (true, 10),
            (true, 60),
            (false, 2050),
            (false, 2060),
            (false, 2100),
        ] {
            let event = button.update(raw, at);
            if event.gesture == Gesture::Short
                && let Some(action) = state.input(Input::XShort, at, context())
            {
                actions.push(action);
            }
            if event.gesture == Gesture::Hold
                && let Some(action) = state.input(Input::XHold, at, context())
            {
                actions.push(action);
            }
            check_eq!(state.tick(at), None);
        }
        check_eq!(actions, [Action::LiveDetails]);
        check_eq!(state.screen(), Screen::Live);
        let Action::Refresh { id } = state.input(Input::XHold, 5000, context()).checked()? else {
            return Err("expected a directory refresh".into());
        };
        check!(state.complete(id, Completion::listed([Slot::Empty; 4], [None; 4])));
        let Action::Save {
            overwrite: false,
            id: _,
            slot: 0,
            revision: 7,
        } = state.input(Input::XShort, 5100, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        Ok(())
    }

    /// Loaded pages wrap, Back cancels confirmations, and reversed gesture time produces an explicit Clock error.
    ///
    /// # Errors
    /// Returns an error for incorrect page wraparound, failed confirmation cancellation or an unreported clock
    /// reversal.
    #[test]
    fn loading_pages_back_confirmation_cancel_and_clock_reversal_are_bounded() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        open(&mut ui, [Slot::Saved { generation: 1 }; 4])?;
        let Action::Load { id, slot: 0 } = ui.input(Input::Click, 2100, context()).checked()? else {
            return Err("expected a load of the selected slot".into());
        };
        check!(ui.complete(id, Completion::loaded(3)));
        check_eq!(ui.input(Input::Turn(-1), 2200, context()), None);
        check_eq!(ui.page(), 2);
        check_eq!(ui.input(Input::Back, 2201, context()), None);
        check_eq!(ui.screen(), Screen::Slots);
        check_eq!(ui.input(Input::XDown, 2300, context()), None);
        check_eq!(ui.input(Input::XUp, 2301, context()), None);
        check_eq!(ui.input(Input::Back, 2302, context()), None);
        check_eq!(ui.screen(), Screen::Slots);
        check_eq!(ui.input(Input::XDown, 2400, context()), None);
        check_eq!(ui.input(Input::XUp, 2399, context()), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Clock));
        Ok(())
    }

    /// Opens `ui` using a semantic X hold and completes all four entries with `slot` plus distinct named identities.
    ///
    /// # Errors
    /// Returns an error for a missing directory operation or failure to accept its completion.
    fn named_directory(
        ui: &mut CaptureUi,
        slot: Slot,
    ) -> Result<(), String> {
        let Action::Refresh { id } = ui.input(Input::XHold, 0, context()).checked()? else {
            return Err("expected a directory refresh".into());
        };
        check!(ui.complete(
            id,
            Completion::listed(
                [slot; 4],
                [
                    Some(identity(1)),
                    Some(identity(2)),
                    Some(identity(3)),
                    Some(identity(4))
                ]
            )
        ));
        Ok(())
    }

    /// Refresh keeps names only for readable slots; stale IDs and wrong operation results preserve the previous
    /// directory.
    ///
    /// # Errors
    /// Returns an error for stale completion acceptance, pending-ID drift or retained unreadable labels.
    #[test]
    fn listing_keeps_identity_only_for_readable_slots_and_ignores_stale_replies() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        named_directory(&mut ui, Slot::Saved { generation: 1 })?;
        let previous = *ui.identities();
        let Action::Refresh { id } = ui.input(Input::XHold, 10, context()).checked()? else {
            return Err("expected a directory refresh".into());
        };
        let listed = Completion::listed(
            [
                Slot::Saved { generation: 2 },
                Slot::SavedBlocked { generation: 1 },
                Slot::Empty,
                Slot::Corrupt,
            ],
            [
                Some(identity(8)),
                Some(identity(9)),
                Some(identity(10)),
                Some(identity(11)),
            ],
        );
        check!(!ui.complete(id.checked_sub(1).checked()?, listed));
        check_eq!(ui.identities(), &previous);
        check!(!ui.complete(id, Completion::saved(2, identity(12))));
        check_eq!(ui.identities(), &previous);
        check_eq!(ui.pending(), Some(id));
        check!(ui.complete(id, listed));
        check_eq!(ui.identities(), &[Some(identity(8)), Some(identity(9)), None, None]);
        Ok(())
    }

    /// Matching I/O failure clears only the original slot's identity, except refresh failure clears the whole
    /// directory.
    ///
    /// # Errors
    /// Returns an error for a mismatched request or invalidation of the wrong labels after a storage failure.
    #[test]
    fn matching_io_failure_clears_only_affected_identity_and_refresh_failure_clears_directory() -> Result<(), String> {
        for operation in [Operation::Load, Operation::Save, Operation::Reset, Operation::Refresh] {
            let mut ui = CaptureUi::new();
            named_directory(
                &mut ui,
                if operation == Operation::Reset {
                    Slot::SavedBlocked { generation: 1 }
                } else {
                    Slot::Saved { generation: 1 }
                },
            )?;
            check_eq!(ui.input(Input::Turn(2), 10, context()), None);
            let action = match operation {
                Operation::Load => ui.input(Input::Click, 11, context()),
                Operation::Refresh => ui.input(Input::XHold, 11, context()),
                Operation::Save | Operation::Reset => {
                    check_eq!(ui.input(Input::XShort, 11, context()), None);
                    ui.input(Input::Click, 12, context())
                }
            }
            .checked()?;
            let id = ui.pending().checked()?;
            let expected = match operation {
                Operation::Load => Action::Load { id, slot: 2 },
                Operation::Save => {
                    Action::Save {
                        id,
                        slot: 2,
                        revision: 7,
                        overwrite: true,
                    }
                }
                Operation::Reset => Action::Reset { id, slot: 2 },
                Operation::Refresh => Action::Refresh { id },
            };
            check_eq!(action, expected);
            let previous = *ui.identities();
            check!(!ui.complete(id.checked_add(1).checked()?, Completion::failed(UiError::Storage)));
            check_eq!(ui.identities(), &previous);
            check_eq!(ui.input(Input::Back, 13, context()), None);
            check_eq!(ui.input(Input::Turn(1), 14, context()), None);
            check!(ui.complete(id, Completion::failed(UiError::Storage)));
            check_eq!(ui.screen(), Screen::Slots);
            check_eq!(
                *ui.identities(),
                if operation == Operation::Refresh {
                    [None; 4]
                } else {
                    [Some(identity(1)), Some(identity(2)), None, Some(identity(4))]
                }
            );
        }
        Ok(())
    }

    /// Recovery changes screens but retains I/O ownership; matching reset/save completion updates only its slot's name.
    ///
    /// # Errors
    /// Returns an error for a lost operation, changed screen or update to the wrong slot.
    #[test]
    fn reset_and_recovered_save_update_identity_only_when_the_owner_finishes() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        named_directory(&mut ui, Slot::SavedBlocked { generation: 1 })?;
        check_eq!(ui.input(Input::XShort, 10, context()), None);
        let Action::Reset { id, slot: 0 } = ui.input(Input::Click, 11, context()).checked()? else {
            return Err("expected a reset of the selected slot".into());
        };
        check_eq!(ui.input(Input::Recover, 12, context()), Some(Action::Recover));
        check_eq!(ui.pending(), Some(id));
        check!(ui.complete(id, Completion::reset()));
        check_eq!(ui.screen(), Screen::Live);
        check_eq!(*ui.slots().first().checked()?, Slot::Empty);
        check_eq!(
            ui.identities(),
            &[None, Some(identity(2)), Some(identity(3)), Some(identity(4))]
        );
        let Action::Refresh { id: refresh_id } = ui.input(Input::XHold, 13, context()).checked()? else {
            return Err("expected a directory refresh".into());
        };
        check!(ui.complete(refresh_id, Completion::listed([Slot::Empty; 4], [None; 4])));
        let Action::Save {
            id: save_id,
            slot: 0,
            revision: 7,
            overwrite: false,
        } = ui.input(Input::XShort, 14, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        check_eq!(ui.input(Input::Recover, 15, context()), Some(Action::Recover));
        check_eq!(ui.pending(), Some(save_id));
        check!(ui.complete(save_id, Completion::saved(1, identity(5))));
        check_eq!(ui.screen(), Screen::Live);
        check_eq!(ui.identities(), &[Some(identity(5)), None, None, None]);
        Ok(())
    }

    /// Timeout hides the unconfirmed slot identity without releasing its completion fence or dismissing the timeout on
    /// late success.
    ///
    /// # Errors
    /// Returns an error for premature release of the original slot, stale labels or dismissal of the timeout.
    #[test]
    fn timed_out_operation_hides_unconfirmed_identity_and_retains_its_completion_fence() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        named_directory(&mut ui, Slot::Saved { generation: 1 })?;
        check_eq!(ui.input(Input::XShort, 10, context()), None);
        let Action::Save {
            id,
            slot: 0,
            revision: 7,
            overwrite: _,
        } = ui.input(Input::Click, 11, context()).checked()?
        else {
            return Err("expected Save with the requested slot and revision".into());
        };
        check_eq!(ui.tick(11 + OPERATION_TIMEOUT_MS), None);
        check_eq!(
            ui.identities(),
            &[None, Some(identity(2)), Some(identity(3)), Some(identity(4))]
        );
        check_eq!(ui.pending(), Some(id));
        check!(ui.complete(id, Completion::saved(2, identity(6))));
        check_eq!(ui.screen(), Screen::Error(UiError::Timeout));
        check_eq!(
            ui.identities(),
            &[
                Some(identity(6)),
                Some(identity(2)),
                Some(identity(3)),
                Some(identity(4))
            ]
        );
        Ok(())
    }

    /// A save reaching maximum generation stays readable and immediately switches replacement to explicit Reset without
    /// directory refresh.
    ///
    /// # Errors
    /// Returns an error for a lost last generation, incorrect confirmation flow or changes to unrelated slots.
    #[test]
    fn final_generation_save_stays_readable_and_requires_reset_without_refresh() -> Result<(), String> {
        for (before, after, expected_screen) in [
            (1, 2, Screen::ConfirmOverwrite),
            (u64::MAX - 2, u64::MAX - 1, Screen::ConfirmOverwrite),
            (u64::MAX - 1, u64::MAX, Screen::ConfirmReset),
        ] {
            let mut ui = CaptureUi::new();
            named_directory(&mut ui, Slot::Saved { generation: before })?;
            let originals = *ui.identities();
            check_eq!(ui.input(Input::Turn(2), 10, context()), None);
            check_eq!(ui.input(Input::XShort, 11, context()), None);
            check_eq!(ui.screen(), Screen::ConfirmOverwrite);
            let Action::Save {
                id,
                slot: 2,
                overwrite: true,
                revision: 7,
            } = ui.input(Input::Click, 12, context()).checked()?
            else {
                return Err("expected Save with the requested slot and revision".into());
            };
            check!(ui.complete(id, Completion::saved(after, identity(9))));
            check_eq!(ui.screen(), Screen::Slots);
            // The final generation remains readable; overflow blocks only replacement.
            let Action::Load { id: load_id, slot: 2 } = ui.input(Input::Click, 13, context()).checked()? else {
                return Err("expected a load of the selected slot".into());
            };
            check!(ui.complete(load_id, Completion::loaded(2)));
            check_eq!(ui.input(Input::Back, 14, context()), None);
            check_eq!(ui.input(Input::XShort, 15, context()), None);
            check_eq!(ui.screen(), expected_screen, "generation {after}");
            check_eq!(ui.pending(), None);
            // Cancelling must retain the newly saved identity and every other slot.
            check_eq!(ui.input(Input::Back, 16, context()), None);
            check_eq!(*ui.identities().get(2).checked()?, Some(identity(9)));
            for index in [0, 1, 3] {
                check_eq!(*ui.slots().get(index).checked()?, Slot::Saved { generation: before });
                check_eq!(*ui.identities().get(index).checked()?, *originals.get(index).checked()?);
            }
            if after == u64::MAX {
                check_eq!(ui.input(Input::XShort, 17, context()), None);
                let Action::Reset { id: reset_id, slot: 2 } = ui.input(Input::Click, 18, context()).checked()? else {
                    return Err("expected a reset of the selected slot".into());
                };
                check!(ui.complete(reset_id, Completion::reset()));
                check_eq!(*ui.slots().get(2).checked()?, Slot::Empty);
                check_eq!(*ui.identities().get(2).checked()?, None);
                for index in [0, 1, 3] {
                    check_eq!(*ui.slots().get(index).checked()?, Slot::Saved { generation: before });
                    check_eq!(*ui.identities().get(index).checked()?, *originals.get(index).checked()?);
                }
            }
        }
        Ok(())
    }

    /// Late maximum-generation save completes its original slot after Back/Recover/timeout without changing the current
    /// screen or other slots.
    ///
    /// # Errors
    /// Returns an error for screen drift, a lost completion or changed sibling slots after navigation or timeout.
    #[test]
    fn hidden_final_generation_completion_updates_original_slot_and_keeps_screen() -> Result<(), String> {
        for hide in 0_u8..3 {
            let mut ui = CaptureUi::new();
            named_directory(
                &mut ui,
                Slot::Saved {
                    generation: u64::MAX - 1,
                },
            )?;
            check_eq!(ui.input(Input::XShort, 10, context()), None);
            let Action::Save {
                id,
                slot: 0,
                revision: 7,
                overwrite: _,
            } = ui.input(Input::Click, 11, context()).checked()?
            else {
                return Err("expected Save with the requested slot and revision".into());
            };
            match hide {
                0 => {
                    check_eq!(ui.input(Input::Back, 12, context()), None);
                    check_eq!(ui.input(Input::Turn(1), 13, context()), None);
                }
                1 => {
                    check_eq!(ui.input(Input::Recover, 12, context()), Some(Action::Recover));
                }
                _ => {
                    check_eq!(ui.tick(11 + OPERATION_TIMEOUT_MS), None);
                }
            }
            let screen = ui.screen();
            check_eq!(ui.pending(), Some(id));
            check!(ui.complete(id, Completion::saved(u64::MAX, identity(8))));
            check_eq!(ui.pending(), None);
            check_eq!(ui.screen(), screen);
            check_eq!(
                *ui.slots().first().checked()?,
                Slot::SavedBlocked { generation: u64::MAX }
            );
            check_eq!(*ui.identities().first().checked()?, Some(identity(8)));
            for index in 1..4 {
                check_eq!(
                    *ui.slots().get(index).checked()?,
                    Slot::Saved {
                        generation: u64::MAX - 1
                    }
                );
                check_eq!(
                    *ui.identities().get(index).checked()?,
                    Some(identity(u8::try_from(index).checked()?.checked_add(1).checked()?))
                );
            }
        }
        Ok(())
    }

    /// Checks only directory replies expose rows and all four in-place updates match one refresh.
    ///
    /// # Errors
    /// Returns an error for a missing refresh or directory entry, an out-of-bounds write or completion aliasing.
    #[test]
    fn listing_writes_stay_bounded_and_do_not_alias_other_operations() -> Result<(), String> {
        let mut listing = Completion::listed([Slot::Unavailable; 4], [None; 4]);
        let expected = [
            Slot::Saved { generation: 1 },
            Slot::Empty,
            Slot::Corrupt,
            Slot::SavedBlocked { generation: 4 },
        ];
        for (index, (state, address)) in expected.into_iter().zip(1..=4).enumerate() {
            *listing.listing_mut(index).ok_or("missing listing row")? = (state, Some(identity(address)));
        }
        for index in [4, usize::MAX] {
            check!(listing.listing_mut(index).is_none());
        }
        for mut result in [
            Completion::saved(1, identity(1)),
            Completion::loaded(1),
            Completion::reset(),
            Completion::failed(UiError::Storage),
        ] {
            check!(result.listing_mut(0).is_none());
            check!(result.listing_mut(3).is_none());
        }
        let mut ui = CaptureUi::new();
        let Some(Action::Refresh { id }) = ui.input(Input::XHold, 0, context()) else {
            return Err("missing refresh".into());
        };
        check!(ui.complete_ref(id, &listing));
        check_eq!(ui.slots(), &expected);
        check_eq!(ui.identities(), &[Some(identity(1)), None, None, Some(identity(4))]);
        Ok(())
    }
}
