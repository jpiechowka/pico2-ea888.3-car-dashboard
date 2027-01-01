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
//! Producer warning episodes, completed-page acknowledgment fences and stale-data latch behavior.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Producer warning episodes, completed-page acknowledgment fences and stale-data latch behavior.
    use dashboard_core::warning_state::Attention;
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::alarms::{RuleIndex, Status};
    use dashboard_host_validation::samples::{Quality, SensorId};
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::warning_state::{RequestError, WarningCommand, WarningRequests};

    use super::checks::{Checked as _, check, check_eq};
    /// Returns the bounded rule index `i`; fails outside the 64-rule catalogue.
    ///
    /// # Errors
    /// Returns an error for a rule index outside the 64-entry catalogue.
    fn index(i: usize) -> Result<RuleIndex, String> { RuleIndex::new(i).checked() }
    /// Returns one validated boost rule with 100ms on/off dwell, `latch` retention and `snooze` seconds.
    /// Installs reachable onboard acknowledgment; invalid fixture settings return errors.
    ///
    /// # Errors
    /// Returns an error for a missing boost widget or rejected warning and acknowledgment settings.
    fn config(
        latch: bool,
        snooze: u16,
    ) -> Result<ValidatedConfig, String> {
        let mut settings = default_config();
        settings.widgets.truncate(1);
        let w = &mut settings.widgets.first_mut().checked()?.warning;
        w.enabled = true;
        w.trigger = 2.;
        w.clear = 1.;
        w.on_ms = 100;
        w.off_ms = 100;
        w.advanced.latch = latch;
        w.advanced.snooze_s = snooze;
        settings.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        validate(settings).checked()
    }
    /// Admits boost `x` in bar and fixed companion values into `model` at `at` milliseconds; fails on rejection.
    ///
    /// # Errors
    /// Returns an error for a rejected boost batch at the supplied time.
    fn sample(
        model: &mut AcquisitionModel<&ValidatedConfig>,
        x: f32,
        at: u64,
    ) -> Result<(), String> {
        check!(model.ingest_batch([x, 90., 95., 80., 30., 700., 13.8, 1.], at));
        Ok(())
    }
    /// Returns a rule-zero acknowledgment with `request_id`, fenced to `model`'s current run/event watermark.
    /// Fails if the fixture has exhausted its run identity.
    ///
    /// # Errors
    /// Returns an error for a missing run identity for the acknowledgment.
    fn command(
        model: &AcquisitionModel<&ValidatedConfig>,
        request_id: u64,
    ) -> Result<WarningCommand, String> {
        let snapshot = model.snapshot();
        Ok(WarningCommand {
            request_id,
            run_id: snapshot.warning_run_id().checked()?,
            observed_event_serial: snapshot.warning_event_serial(),
            rules: 1,
        })
    }
    /// A fault preserves the latch; qualified clear and acknowledgment release it in either order.
    ///
    /// # Errors
    /// Returns an error for a stale sample clearing the latch or incorrect release order.
    #[test]
    fn latch_clear_and_ack_work_in_both_orders_and_stale_never_clears() -> Result<(), String> {
        for ack_first in [false, true] {
            let settings = config(true, 0)?;
            let mut model = AcquisitionModel::demo_configured(&settings);
            sample(&mut model, 3., 0)?;
            sample(&mut model, 3., 100)?;
            check!(model.snapshot().warning_eligibility(index(0)?, 100).latched);
            if ack_first {
                let cmd = command(&model, 1)?;
                check_eq!(model.apply_warning_command(cmd, 100).accepted, 1);
            }
            check!(model.mark_fault(SensorId::Boost, Quality::TransportError, 110));
            let eligibility = model.snapshot().warning_eligibility(index(0)?, 110);
            check_eq!(eligibility.status, Status::Unavailable);
            check!(eligibility.latched);
            check!(eligibility.visible());
            sample(&mut model, 0., 200)?;
            sample(&mut model, 0., 300)?;
            check_eq!(model.snapshot().rule_status_at(index(0)?, 300), Status::Normal);
            check_eq!(model.snapshot().warning_eligibility(index(0)?, 300).latched, !ack_first);
            if !ack_first {
                let cmd = command(&model, 1)?;
                check_eq!(model.apply_warning_command(cmd, 300).accepted, 1);
            }
            check!(!model.snapshot().warning_eligibility(index(0)?, 300).latched);
        }
        Ok(())
    }
    /// Retries preserve snooze deadlines, while old events/runs/times cannot acknowledge a newer episode.
    ///
    /// # Errors
    /// Returns an error for an accepted stale command or a replay with new effects.
    #[test]
    fn commands_reject_newer_episodes_old_runs_and_replays_are_idempotent() -> Result<(), String> {
        let settings = config(true, 5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let old = command(&model, 1)?;
        let accepted = model.apply_warning_command(old, 100);
        check_eq!(accepted.accepted, 1);
        let first = model.snapshot();
        check_eq!(
            first.warning_eligibility(index(0)?, 100).attention_gate,
            Attention::Snoozed
        );
        check_eq!(model.apply_warning_command(old, 200), accepted);
        model.tick(5100);
        check_eq!(
            model.snapshot().warning_eligibility(index(0)?, 5100).attention_gate,
            Attention::Enabled
        );
        check!(first.publication_identity() != model.snapshot().publication_identity());
        sample(&mut model, 0., 5200)?;
        sample(&mut model, 0., 5300)?;
        sample(&mut model, 3., 5400)?;
        sample(&mut model, 3., 5500)?;
        check_eq!(
            model
                .apply_warning_command(WarningCommand { request_id: 2, ..old }, 5500)
                .rejected,
            1
        );
        check!(!model.snapshot().warning_eligibility(index(0)?, 5500).acknowledged);
        let current = command(&model, 3)?;
        check_eq!(
            model
                .apply_warning_command(
                    WarningCommand {
                        run_id: current.run_id + 1,
                        ..current
                    },
                    5500
                )
                .rejected,
            1
        );
        check_eq!(model.apply_warning_command(current, 5499).rejected, 1);
        check_eq!(model.apply_warning_command(current, 5500).accepted, 1);
        check_eq!(model.apply_warning_command(old, 5500).rejected, 1);
        check!(model.reset_statistics(1));
        check!(model.snapshot().warning_eligibility(index(0)?, 5500).acknowledged);
        let replacement = AcquisitionModel::demo_configured(&settings);
        check!(replacement.snapshot().warning_run_id() != model.snapshot().warning_run_id());
        Ok(())
    }
    /// A partial command sets independent deadlines. A reversed tick clears the remaining one and preserves latches.
    ///
    /// # Errors
    /// Returns an error for an invalid fixture, leaked acknowledgment, stale snooze or lost episode.
    #[test]
    fn partial_snooze_expiry_and_reversal_preserve_other_episode_state() -> Result<(), String> {
        let mut draft = config(true, 5)?.config().clone();
        let mut sibling = draft.widgets.first().checked()?.clone();
        sibling.id = 2;
        sibling.placement.column = 1;
        sibling.warning.advanced.snooze_s = 10;
        draft.widgets.push(sibling).checked()?;
        let settings = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let cmd = WarningCommand {
            rules: 7,
            ..command(&model, 1)?
        };
        let outcome = model.apply_warning_command(cmd, 100);
        check_eq!((outcome.accepted, outcome.rejected), (3, 4));
        for (at, mask) in [(5099, 3_u8), (5100, 2), (5098, 0), (10_100, 0)] {
            model.tick(at);
            let before = model.snapshot();
            for slot in 0..2 {
                let entry = before.warning_eligibility(index(slot)?, at);
                check!(entry.latched && entry.acknowledged);
                check_eq!(entry.attention_gate == Attention::Snoozed, mask & (1_u8 << slot) != 0);
            }
            model.tick(at);
            check_eq!(before.publication_identity(), model.snapshot().publication_identity());
        }
        Ok(())
    }

    /// A requester owns one pending command and consumes only one matching producer result.
    ///
    /// # Errors
    /// Returns an error for a duplicate pending command or a mismatched reply accepted.
    #[test]
    fn requester_has_one_pending_command_and_requires_matching_result() -> Result<(), String> {
        let settings = config(true, 0)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let snapshot = model.snapshot();
        let mut requests = WarningRequests::new();
        let cmd = requests
            .request(snapshot.warning_run_id().checked()?, snapshot.warning_event_serial(), 1)
            .checked()?;
        check_eq!(
            requests.request(cmd.run_id, cmd.observed_event_serial, 1),
            Err(RequestError::Busy)
        );
        check_eq!(requests.pending(), Some(cmd));
        let result = model.apply_warning_command(cmd, 100);
        check!(requests.complete(result));
        check_eq!(requests.pending(), None);
        check!(!requests.complete(result));
        Ok(())
    }

    /// Statistics reset preserves acknowledgment state; a new critical episode cancels snooze without losing old
    /// acknowledgment.
    ///
    /// # Errors
    /// Returns an error for an erased latch or snooze retained after a new event.
    #[test]
    fn statistics_reset_preserves_unacknowledged_latch_and_new_event_cancels_every_snooze() -> Result<(), String> {
        let mut draft = config(true, 5)?.config().clone();
        let mut other = draft.widgets.first().checked()?.clone();
        other.id = 2;
        other.placement.column = 1;
        other.warning.trigger = 4.;
        other.warning.clear = 3.;
        other.warning.advanced.priority = Priority::Critical;
        draft.widgets.push(other).checked()?;
        let settings = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 2., 0)?;
        sample(&mut model, 2., 100)?;
        check!(model.reset_statistics(1));
        check!(!model.snapshot().warning_eligibility(index(0)?, 100).acknowledged);
        let cmd = command(&model, 1)?;
        check_eq!(model.apply_warning_command(cmd, 100).accepted, 1);
        model.tick(100);
        check_eq!(
            model.snapshot().warning_eligibility(index(0)?, 100).attention_gate,
            Attention::Snoozed
        );
        sample(&mut model, 4., 200)?;
        sample(&mut model, 4., 300)?;
        let snapshot = model.snapshot();
        check_eq!(
            snapshot.warning_eligibility(index(0)?, 300).attention_gate,
            Attention::Enabled
        );
        check!(snapshot.warning_eligibility(index(0)?, 300).acknowledged);
        check!(!snapshot.warning_eligibility(index(1)?, 300).acknowledged);
        // This completed-page watermark predates rule1: producer admits the new event first.
        let result = model.apply_warning_command(
            WarningCommand {
                request_id: 2,
                rules: 3,
                ..cmd
            },
            300,
        );
        check_eq!(result.accepted, 1);
        check_eq!(result.rejected, 2);
        check!(model.snapshot().warning_eligibility(index(1)?, 300).attention());
        Ok(())
    }
    /// Returns eight complete views of independent latching rules with `seconds` of snooze per acknowledgment.
    ///
    /// # Errors
    /// Returns an error if the layout or warning policy fails admission.
    fn full_bank(seconds: u16) -> Result<ValidatedConfig, String> {
        let seed = config(true, seconds)?.config().clone();
        let mut draft = seed.clone();
        draft.widgets.clear();
        draft.views.clear();
        for view in 1..=8 {
            draft
                .views
                .push(View {
                    id: view,
                    name: "View".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for cell in 0..8 {
                let mut w = seed.widgets.first().checked()?.clone();
                w.id = u16::try_from(draft.widgets.len()).checked()?.strict_add(1);
                w.view = view;
                w.placement.column = cell & 3;
                w.placement.row = cell >> 2_u8;
                draft.widgets.push(w).checked()?;
            }
        }
        validate(draft).checked()
    }

    /// All 64 widget rules receive independent event serials and acknowledgment bits, including bit 63.
    ///
    /// # Errors
    /// Returns an error for an aliased rule bit or command routed to the wrong sensor.
    #[test]
    fn all64_rules_and_rule63_commands_do_not_alias_channels() -> Result<(), String> {
        let settings = full_bank(0)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        check_eq!(model.snapshot().warning_event_serial(), 64);
        let result = model.apply_warning_command(
            WarningCommand {
                rules: u64::MAX,
                ..command(&model, 1)?
            },
            100,
        );
        check_eq!(result.accepted, u64::MAX);
        check_eq!(result.rejected, 0);
        check!(model.snapshot().warning_eligibility(index(63)?, 100).acknowledged);
        Ok(())
    }
    /// Reactivating every slot interrupts all snoozes while retaining a distinct serial per slot.
    ///
    /// # Errors
    /// Returns an error for stale attention, premature cancellation or a lost episode fence.
    #[test]
    fn simultaneous_reactivation_interrupts_every_snooze_and_preserves_serial_order() -> Result<(), String> {
        let settings = full_bank(5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let all = WarningCommand {
            rules: u64::MAX,
            ..command(&model, 1)?
        };
        check_eq!(model.apply_warning_command(all, 100).accepted, u64::MAX);
        sample(&mut model, 0., 200)?;
        sample(&mut model, 0., 300)?;
        sample(&mut model, 3., 400)?;
        let before = model.snapshot();
        sample(&mut model, 3., 500)?;
        let after = model.snapshot();
        check_eq!(after.warning_event_serial(), 128);
        for slot in 0..MAX_WIDGETS {
            let rule = index(slot)?;
            check_eq!(before.warning_eligibility(rule, 400).attention_gate, Attention::Snoozed);
            let active = after.warning_eligibility(rule, 500);
            check!(active.latched && !active.acknowledged && active.attention());
            check_eq!(active.attention_gate, Attention::Enabled);
        }
        let receipt = model.apply_warning_command(
            WarningCommand {
                request_id: 2,
                observed_event_serial: 96,
                ..all
            },
            500,
        );
        check_eq!(receipt.accepted, 0x0000_0000_FFFF_FFFF);
        check_eq!(receipt.rejected, 0xFFFF_FFFF_0000_0000);
        Ok(())
    }

    /// Ticks cannot confirm clear dwell; an admitted clear sample or stale expiry hides an unlatched warning.
    ///
    /// # Errors
    /// Returns an error for a visible nonlatched alarm after clear or loss of freshness.
    #[test]
    fn nonlatched_clear_and_stale_stop_visibility_without_tick_confirming_clear() -> Result<(), String> {
        let settings = config(false, 0)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        sample(&mut model, 0., 200)?;
        for at in 201..300 {
            model.tick(at);
        }
        check!(model.snapshot().warning_eligibility(index(0)?, 299).visible());
        sample(&mut model, 0., 300)?;
        check!(!model.snapshot().warning_eligibility(index(0)?, 300).visible());
        sample(&mut model, 3., 400)?;
        sample(&mut model, 3., 500)?;
        model.tick(1001);
        check!(!model.snapshot().warning_eligibility(index(0)?, 1001).visible());
        Ok(())
    }
    /// Snooze expiry saturates at the maximum millisecond timestamp and restores attention exactly there.
    ///
    /// # Errors
    /// Returns an error for an overflowed deadline or attention still suppressed at expiry.
    #[test]
    fn snooze_saturates_at_maximum_clock_and_expiry_resumes_attention() -> Result<(), String> {
        let settings = config(true, 5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., u64::MAX - 300)?;
        sample(&mut model, 3., u64::MAX - 200)?;
        let cmd = command(&model, 1)?;
        check_eq!(model.apply_warning_command(cmd, u64::MAX - 200).accepted, 1);
        model.tick(u64::MAX - 1);
        check_eq!(
            model
                .snapshot()
                .warning_eligibility(index(0)?, u64::MAX - 1)
                .attention_gate,
            Attention::Snoozed
        );
        model.tick(u64::MAX);
        check!(model.snapshot().warning_eligibility(index(0)?, u64::MAX).attention());
        Ok(())
    }
    /// Cleared and stale latch labels preserve the underlying Normal versus Unavailable raw status.
    ///
    /// # Errors
    /// Returns an error for a latch or stale label inconsistent with raw status.
    #[test]
    fn latch_cleared_label_and_stale_label_preserve_raw_status() -> Result<(), String> {
        let settings = config(true, 0)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        sample(&mut model, 0., 200)?;
        sample(&mut model, 0., 300)?;
        check_eq!(
            model.snapshot().warning_eligibility(index(0)?, 300).label(),
            "CLEARED / ACK"
        );
        model.tick(801);
        let eligibility = model.snapshot().warning_eligibility(index(0)?, 801);
        check_eq!(eligibility.label(), "LATCHED / DATA STALE");
        check_eq!(eligibility.status, Status::Unavailable);
        Ok(())
    }

    /// Remembered visibility after a transport fault does not bypass fresh activation dwell or its new event.
    ///
    /// # Errors
    /// Returns an error for a remembered latch bypassing post-fault activation dwell.
    #[test]
    fn remembered_latch_does_not_skip_raw_on_dwell_after_a_fault() -> Result<(), String> {
        let settings = config(true, 0)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        check!(model.mark_fault(SensorId::Boost, Quality::TransportError, 110));
        sample(&mut model, 3., 200)?;
        let eligibility = model.snapshot().warning_eligibility(index(0)?, 200);
        check_eq!(eligibility.status, Status::Pending);
        check!(eligibility.latched);
        sample(&mut model, 3., 300)?;
        check_eq!(model.snapshot().warning_event_serial(), 2);
        Ok(())
    }

    /// Moving directly between low/high violations of one outside-window rule retains its event identity.
    ///
    /// # Errors
    /// Returns an error for a new episode created by a change of window side.
    #[test]
    fn outside_window_side_change_stays_in_same_episode() -> Result<(), String> {
        let mut draft = config(true, 0)?.config().clone();
        let w = &mut draft.widgets.first_mut().checked()?.warning;
        w.mode = LimitMode::OutsideWindow;
        w.trigger = 0.;
        w.clear = 1.;
        w.advanced.trigger_high = 3.;
        w.advanced.clear_high = 2.;
        let settings = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 0., 0)?;
        sample(&mut model, 0., 100)?;
        let serial = model.snapshot().warning_event_serial();
        sample(&mut model, 3., 200)?;
        sample(&mut model, 3., 300)?;
        check_eq!(model.snapshot().warning_event_serial(), serial);
        check_eq!(model.snapshot().rule_status_at(index(0)?, 300), Status::Active);
        Ok(())
    }
    /// Battery/EGT windows require running/measured-manifold context before starting their 100ms dwell.
    ///
    /// # Errors
    /// Returns an error for a window rule evaluated without the required running or EGT context.
    #[test]
    fn contextual_windows_keep_running_and_measured_manifold_qualification() -> Result<(), String> {
        use dashboard_host_validation::alarms::{Context, EgtLocation};
        use dashboard_host_validation::samples::{Quantity, Sample, Source};
        for channel in [Channel::Battery, Channel::Egt] {
            let mut draft = config(true, 0)?.config().clone();
            let mut w = default_widget(channel, 1, 1, draft.widgets.first().checked()?.placement);
            w.warning.enabled = true;
            w.warning.mode = LimitMode::OutsideWindow;
            w.warning.on_ms = 100;
            w.warning.off_ms = 100;
            (
                w.warning.trigger,
                w.warning.clear,
                w.warning.advanced.trigger_high,
                w.warning.advanced.clear_high,
            ) = if channel == Channel::Battery {
                (10., 11., 16., 15.)
            } else {
                (100., 200., 1000., 900.)
            };
            *draft.widgets.first_mut().checked()? = w;
            let settings = validate(draft).checked()?;
            let mut model = AcquisitionModel::demo_configured(&settings);
            for (at, qualified, expected) in [
                (0, false, Status::Unavailable),
                (100, false, Status::Unavailable),
                (200, true, Status::Pending),
                (300, true, Status::Active),
            ] {
                let sample = Sample {
                    value: if channel == Channel::Battery {
                        Quantity::ModuleVolts(10.)
                    } else {
                        Quantity::ExhaustC(100.)
                    },
                    source: Source::Demo,
                    sequence: at + 1,
                    received_at_ms: at,
                };
                let context = Context {
                    source: Source::Demo,
                    sequence: at + 1,
                    received_at_ms: at,
                    running: Some(qualified),
                    warm: None,
                    load_percent: None,
                    fuel_cut: None,
                    target_lambda: None,
                    egt_location: if qualified {
                        EgtLocation::MeasuredManifold
                    } else {
                        EgtLocation::Modeled
                    },
                };
                model.ingest_contextual(sample, Some(context), at).checked()?;
                check_eq!(model.snapshot().rule_status_at(index(0)?, at), expected);
            }
        }
        Ok(())
    }

    /// An exact command retry changes neither publication identity nor the original five-second snooze deadline.
    ///
    /// # Errors
    /// Returns an error for a retry that changes publication or renews snooze.
    #[test]
    fn exact_transport_retry_does_not_mutate_publication_or_snooze_deadline() -> Result<(), String> {
        let settings = config(true, 5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let cmd = command(&model, 1)?;
        let result = model.apply_warning_command(cmd, 100);
        let before = model.snapshot();
        check_eq!(model.apply_warning_command(cmd, 100), result);
        check_eq!(before.publication_identity(), model.snapshot().publication_identity());
        check_eq!(model.apply_warning_command(cmd, 200).accepted, cmd.rules);
        model.tick(5100);
        check_eq!(
            model.snapshot().warning_eligibility(index(0)?, 5100).attention_gate,
            Attention::Enabled
        );
        Ok(())
    }

    /// Feedback appears once for the pending result; replacement acquisition runs reject and retire old requests.
    ///
    /// # Errors
    /// Returns an error for an unrelated result releasing the outstanding request.
    #[test]
    fn completed_page_request_waits_for_exact_current_run_result() -> Result<(), String> {
        use dashboard_host_validation::status_led::PresentedWarning;
        use dashboard_host_validation::warning_state::WarningFeedback;
        let settings = config(true, 5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let snap = model.snapshot();
        let page = PresentedWarning {
            rules: 1,
            event_serial: snap.warning_event_serial(),
            run_id: snap.warning_run_id().checked()?,
        };
        let mut requests = WarningRequests::new();
        let cmd = requests.request_presented(page).checked()?;
        check_eq!(requests.request_presented(page), Err(RequestError::Busy));
        check_eq!(requests.observe(&snap), None);
        check_eq!(model.apply_warning_command(cmd, 101).accepted, cmd.rules);
        check_eq!(requests.observe(&model.snapshot()), Some(WarningFeedback::Accepted));
        check_eq!(requests.observe(&model.snapshot()), None);
        let pending = requests.request_presented(page).checked()?;
        check_eq!(requests.pending(), Some(pending));
        let replacement = AcquisitionModel::demo_configured(&settings);
        check_eq!(
            requests.observe(&replacement.snapshot()),
            Some(WarningFeedback::Rejected)
        );
        check_eq!(requests.pending(), None);
        check_eq!(requests.observe(&model.snapshot()), None);
        Ok(())
    }

    /// A queued newer frame cannot expand the completed-page watermark used to acknowledge a reused rule bit.
    ///
    /// # Errors
    /// Returns an error for an old page acknowledgment applied to a newer hidden episode.
    #[test]
    fn old_completed_page_cannot_ack_new_hidden_episode_with_same_bit() -> Result<(), String> {
        use dashboard_host_validation::dashboard::Overlay;
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::pages::Page;
        use dashboard_host_validation::status_led::{PresentedLed, PresentedScene};
        use dashboard_host_validation::view_state::WarningPager;
        let settings = config(true, 5)?;
        let mut model = AcquisitionModel::demo_configured(&settings);
        sample(&mut model, 3., 0)?;
        sample(&mut model, 3., 100)?;
        let mut pager = WarningPager::new();
        let snapshot = model.snapshot();
        let old = PresentedScene::capture(
            &settings,
            &snapshot,
            Page::Dashboard,
            1,
            pager.select(&settings, &snapshot, 1, 100, true).map(Overlay::warnings),
            100,
        );
        let mut shown = PresentedLed::new();
        let first = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check!(shown.submit(first, old));
        check!(shown.complete(first));
        sample(&mut model, 0., 200)?;
        sample(&mut model, 0., 300)?;
        sample(&mut model, 3., 400)?;
        sample(&mut model, 3., 500)?;
        let latest = model.snapshot();
        let next = PresentedScene::capture(
            &settings,
            &latest,
            Page::Dashboard,
            1,
            pager.select(&settings, &latest, 1, 500, true).map(Overlay::warnings),
            500,
        );
        let second = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        check!(shown.submit(second, next));
        let mut requests = WarningRequests::new();
        let command = requests.request_presented(shown.warning()).checked()?;
        check_eq!(command.observed_event_serial, old.warning.event_serial);
        let result = model.apply_warning_command(command, 501);
        check_eq!((result.accepted, result.rejected), (0, 1));
        check!(!model.snapshot().warning_eligibility(index(0)?, 501).acknowledged);
        check!(shown.complete(second));
        check!(shown.warning().event_serial != command.observed_event_serial);
        Ok(())
    }
}
