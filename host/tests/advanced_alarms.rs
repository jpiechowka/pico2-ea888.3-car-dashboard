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

use dashboard_core::warning_state::Attention;
use dashboard_host_validation::acquisition::AcquisitionModel;
use dashboard_host_validation::alarms::{RuleIndex, Status};
use dashboard_host_validation::samples::{Quality, SensorId};
use dashboard_host_validation::view_config::*;
use dashboard_host_validation::warning_state::{RequestError, WarningCommand, WarningRequests};
/// Returns the bounded rule index `i`; panics outside the 64-rule catalogue.
fn index(i: usize) -> RuleIndex { RuleIndex::new(i).unwrap() }
/// Returns one validated boost rule with 100ms on/off dwell, `latch` retention and `snooze` seconds.
/// Installs reachable onboard acknowledgment; invalid fixture settings panic.
fn config(
    latch: bool,
    snooze: u16,
) -> ValidatedConfig {
    let mut c = default_config();
    c.widgets.truncate(1);
    let w = &mut c.widgets[0].warning;
    w.enabled = true;
    w.trigger = 2.;
    w.clear = 1.;
    w.on_ms = 100;
    w.off_ms = 100;
    w.advanced.latch = latch;
    w.advanced.snooze_s = snooze;
    c.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
    validate(c).unwrap()
}
/// Admits boost `x` in bar and fixed companion values into `m` at `at` milliseconds; panics on rejection.
fn sample(
    m: &mut AcquisitionModel<&ValidatedConfig>,
    x: f32,
    at: u64,
) {
    assert!(m.ingest_batch([x, 90., 95., 80., 30., 700., 13.8, 1.], at));
}
/// Returns a rule-zero acknowledgment with `request_id`, fenced to `m`'s current run/event watermark.
/// Panics if the fixture has exhausted its run identity.
fn command(
    m: &AcquisitionModel<&ValidatedConfig>,
    request_id: u64,
) -> WarningCommand {
    let s = m.snapshot();
    WarningCommand {
        request_id,
        run_id: s.warning_run_id().unwrap(),
        observed_event_serial: s.warning_event_serial(),
        rules: 1,
    }
}
/// A fault preserves the latch; qualified clear and acknowledgment release it in either order.
#[test]
fn latch_clear_and_ack_work_in_both_orders_and_stale_never_clears() {
    for ack_first in [false, true] {
        let c = config(true, 0);
        let mut m = AcquisitionModel::demo_configured(&c);
        sample(&mut m, 3., 0);
        sample(&mut m, 3., 100);
        assert!(m.snapshot().warning_eligibility(index(0), 100).latched);
        if ack_first {
            let cmd = command(&m, 1);
            assert_eq!(m.apply_warning_command(cmd, 100).accepted, 1);
        }
        assert!(m.mark_fault(SensorId::Boost, Quality::TransportError, 110));
        let e = m.snapshot().warning_eligibility(index(0), 110);
        assert_eq!(e.status, Status::Unavailable);
        assert!(e.latched);
        assert!(e.visible());
        sample(&mut m, 0., 200);
        sample(&mut m, 0., 300);
        assert_eq!(m.snapshot().rule_status_at(index(0), 300), Status::Normal);
        assert_eq!(m.snapshot().warning_eligibility(index(0), 300).latched, !ack_first);
        if !ack_first {
            let cmd = command(&m, 1);
            assert_eq!(m.apply_warning_command(cmd, 300).accepted, 1);
        }
        assert!(!m.snapshot().warning_eligibility(index(0), 300).latched);
    }
}
/// Retries preserve snooze deadlines, while old events/runs/times cannot acknowledge a newer episode.
#[test]
fn commands_reject_newer_episodes_old_runs_and_replays_are_idempotent() {
    let c = config(true, 5);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    let old = command(&m, 1);
    let accepted = m.apply_warning_command(old, 100);
    assert_eq!(accepted.accepted, 1);
    let first = m.snapshot();
    assert_eq!(
        first.warning_eligibility(index(0), 100).attention_gate,
        Attention::Snoozed
    );
    assert_eq!(m.apply_warning_command(old, 200), accepted);
    m.tick(5100);
    assert_eq!(
        m.snapshot().warning_eligibility(index(0), 5100).attention_gate,
        Attention::Enabled
    );
    assert_ne!(first.publication_identity(), m.snapshot().publication_identity());
    sample(&mut m, 0., 5200);
    sample(&mut m, 0., 5300);
    sample(&mut m, 3., 5400);
    sample(&mut m, 3., 5500);
    assert_eq!(
        m.apply_warning_command(WarningCommand { request_id: 2, ..old }, 5500)
            .rejected,
        1
    );
    assert!(!m.snapshot().warning_eligibility(index(0), 5500).acknowledged);
    let current = command(&m, 3);
    assert_eq!(
        m.apply_warning_command(
            WarningCommand {
                run_id: current.run_id + 1,
                ..current
            },
            5500
        )
        .rejected,
        1
    );
    assert_eq!(m.apply_warning_command(current, 5499).rejected, 1);
    assert_eq!(m.apply_warning_command(current, 5500).accepted, 1);
    assert_eq!(m.apply_warning_command(old, 5500).rejected, 1);
    assert!(m.reset_statistics(1));
    assert!(m.snapshot().warning_eligibility(index(0), 5500).acknowledged);
    let replacement = AcquisitionModel::demo_configured(&c);
    assert_ne!(replacement.snapshot().warning_run_id(), m.snapshot().warning_run_id());
}
/// A requester owns one pending command and consumes only one matching producer result.
#[test]
fn requester_has_one_pending_command_and_requires_matching_result() {
    let c = config(true, 0);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    let s = m.snapshot();
    let mut requests = WarningRequests::new();
    let cmd = requests
        .request(s.warning_run_id().unwrap(), s.warning_event_serial(), 1)
        .unwrap();
    assert_eq!(
        requests.request(cmd.run_id, cmd.observed_event_serial, 1),
        Err(RequestError::Busy)
    );
    assert_eq!(requests.pending(), Some(cmd));
    let result = m.apply_warning_command(cmd, 100);
    assert!(requests.complete(result));
    assert_eq!(requests.pending(), None);
    assert!(!requests.complete(result));
}

/// Statistics reset preserves acknowledgment state; a new critical episode cancels snooze without losing old
/// acknowledgment.
#[test]
fn statistics_reset_preserves_unacknowledged_latch_and_new_event_cancels_every_snooze() {
    let mut c = config(true, 5).config().clone();
    let mut other = c.widgets[0].clone();
    other.id = 2;
    other.placement.column = 1;
    other.warning.trigger = 4.;
    other.warning.clear = 3.;
    other.warning.advanced.priority = Priority::Critical;
    c.widgets.push(other).unwrap();
    let c = validate(c).unwrap();
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 2., 0);
    sample(&mut m, 2., 100);
    assert!(m.reset_statistics(1));
    assert!(!m.snapshot().warning_eligibility(index(0), 100).acknowledged);
    let cmd = command(&m, 1);
    assert_eq!(m.apply_warning_command(cmd, 100).accepted, 1);
    m.tick(100);
    assert_eq!(
        m.snapshot().warning_eligibility(index(0), 100).attention_gate,
        Attention::Snoozed
    );
    sample(&mut m, 4., 200);
    sample(&mut m, 4., 300);
    let s = m.snapshot();
    assert_eq!(s.warning_eligibility(index(0), 300).attention_gate, Attention::Enabled);
    assert!(s.warning_eligibility(index(0), 300).acknowledged);
    assert!(!s.warning_eligibility(index(1), 300).acknowledged);
    // This completed-page watermark predates rule1: producer admits the new event first.
    let result = m.apply_warning_command(
        WarningCommand {
            request_id: 2,
            rules: 3,
            ..cmd
        },
        300,
    );
    assert_eq!(result.accepted, 1);
    assert_eq!(result.rejected, 2);
    assert!(m.snapshot().warning_eligibility(index(1), 300).attention());
}
/// All 64 widget rules receive independent event serials and acknowledgment bits, including bit 63.
#[test]
fn all64_rules_and_rule63_commands_do_not_alias_channels() {
    let seed = config(true, 0).config().clone();
    let mut c = seed.clone();
    c.widgets.clear();
    c.views.clear();
    for view in 1..=8 {
        c.views
            .push(View {
                id: view,
                name: "View".try_into().unwrap(),
                orientation: None,
            })
            .unwrap();
        for cell in 0..8 {
            let mut w = seed.widgets[0].clone();
            w.id = (view as u16 - 1) * 8 + cell as u16 + 1;
            w.view = view;
            w.placement.column = cell % 4;
            w.placement.row = cell / 4;
            c.widgets.push(w).unwrap();
        }
    }
    let c = validate(c).unwrap();
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    assert_eq!(m.snapshot().warning_event_serial(), 64);
    let result = m.apply_warning_command(
        WarningCommand {
            rules: u64::MAX,
            ..command(&m, 1)
        },
        100,
    );
    assert_eq!(result.accepted, u64::MAX);
    assert_eq!(result.rejected, 0);
    assert!(m.snapshot().warning_eligibility(index(63), 100).acknowledged);
}
/// Ticks cannot confirm clear dwell; an admitted clear sample or stale expiry hides an unlatched warning.
#[test]
fn nonlatched_clear_and_stale_stop_visibility_without_tick_confirming_clear() {
    let c = config(false, 0);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    sample(&mut m, 0., 200);
    for at in 201..300 {
        m.tick(at);
    }
    assert!(m.snapshot().warning_eligibility(index(0), 299).visible());
    sample(&mut m, 0., 300);
    assert!(!m.snapshot().warning_eligibility(index(0), 300).visible());
    sample(&mut m, 3., 400);
    sample(&mut m, 3., 500);
    m.tick(1001);
    assert!(!m.snapshot().warning_eligibility(index(0), 1001).visible());
}
/// Snooze expiry saturates at the maximum millisecond timestamp and restores attention exactly there.
#[test]
fn snooze_saturates_at_maximum_clock_and_expiry_resumes_attention() {
    let c = config(true, 5);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., u64::MAX - 300);
    sample(&mut m, 3., u64::MAX - 200);
    let cmd = command(&m, 1);
    assert_eq!(m.apply_warning_command(cmd, u64::MAX - 200).accepted, 1);
    m.tick(u64::MAX - 1);
    assert_eq!(
        m.snapshot().warning_eligibility(index(0), u64::MAX - 1).attention_gate,
        Attention::Snoozed
    );
    m.tick(u64::MAX);
    assert!(m.snapshot().warning_eligibility(index(0), u64::MAX).attention());
}
/// Cleared and stale latch labels preserve the underlying Normal versus Unavailable raw status.
#[test]
fn latch_cleared_label_and_stale_label_preserve_raw_status() {
    let c = config(true, 0);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    sample(&mut m, 0., 200);
    sample(&mut m, 0., 300);
    assert_eq!(m.snapshot().warning_eligibility(index(0), 300).label(), "CLEARED / ACK");
    m.tick(801);
    let e = m.snapshot().warning_eligibility(index(0), 801);
    assert_eq!(e.label(), "LATCHED / DATA STALE");
    assert_eq!(e.status, Status::Unavailable);
}

/// Remembered visibility after a transport fault does not bypass fresh activation dwell or its new event.
#[test]
fn remembered_latch_does_not_skip_raw_on_dwell_after_a_fault() {
    let c = config(true, 0);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    assert!(m.mark_fault(SensorId::Boost, Quality::TransportError, 110));
    sample(&mut m, 3., 200);
    let e = m.snapshot().warning_eligibility(index(0), 200);
    assert_eq!(e.status, Status::Pending);
    assert!(e.latched);
    sample(&mut m, 3., 300);
    assert_eq!(m.snapshot().warning_event_serial(), 2);
}

/// Moving directly between low/high violations of one outside-window rule retains its event identity.
#[test]
fn outside_window_side_change_stays_in_same_episode() {
    let mut c = config(true, 0).config().clone();
    let w = &mut c.widgets[0].warning;
    w.mode = LimitMode::OutsideWindow;
    w.trigger = 0.;
    w.clear = 1.;
    w.advanced.trigger_high = 3.;
    w.advanced.clear_high = 2.;
    let c = validate(c).unwrap();
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 0., 0);
    sample(&mut m, 0., 100);
    let serial = m.snapshot().warning_event_serial();
    sample(&mut m, 3., 200);
    sample(&mut m, 3., 300);
    assert_eq!(m.snapshot().warning_event_serial(), serial);
    assert_eq!(m.snapshot().rule_status_at(index(0), 300), Status::Active);
}
/// Battery/EGT windows require running/measured-manifold context before starting their 100ms dwell.
#[test]
fn contextual_windows_keep_running_and_measured_manifold_qualification() {
    use dashboard_host_validation::alarms::{Context, EgtLocation};
    use dashboard_host_validation::samples::{Quantity, Sample, Source};
    for channel in [Channel::Battery, Channel::Egt] {
        let mut c = config(true, 0).config().clone();
        let mut w = default_widget(channel, 1, 1, c.widgets[0].placement);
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
        c.widgets[0] = w;
        let c = validate(c).unwrap();
        let mut m = AcquisitionModel::demo_configured(&c);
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
            m.ingest_contextual(sample, Some(context), at).unwrap();
            assert_eq!(m.snapshot().rule_status_at(index(0), at), expected);
        }
    }
}

/// An exact command retry changes neither publication identity nor the original five-second snooze deadline.
#[test]
fn exact_transport_retry_does_not_mutate_publication_or_snooze_deadline() {
    let c = config(true, 5);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    let cmd = command(&m, 1);
    let result = m.apply_warning_command(cmd, 100);
    let before = m.snapshot();
    assert_eq!(m.apply_warning_command(cmd, 100), result);
    assert_eq!(before.publication_identity(), m.snapshot().publication_identity());
    assert_eq!(m.apply_warning_command(cmd, 200).accepted, cmd.rules);
    m.tick(5100);
    assert_eq!(
        m.snapshot().warning_eligibility(index(0), 5100).attention_gate,
        Attention::Enabled
    );
}

/// Feedback appears once for the pending result; replacement acquisition runs reject and retire old requests.
#[test]
fn completed_page_request_waits_for_exact_current_run_result() {
    use dashboard_host_validation::status_led::PresentedWarning;
    use dashboard_host_validation::warning_state::WarningFeedback;
    let c = config(true, 5);
    let mut model = AcquisitionModel::demo_configured(&c);
    sample(&mut model, 3., 0);
    sample(&mut model, 3., 100);
    let snap = model.snapshot();
    let page = PresentedWarning {
        rules: 1,
        event_serial: snap.warning_event_serial(),
        run_id: snap.warning_run_id().unwrap(),
    };
    let mut requests = WarningRequests::new();
    let cmd = requests.request_presented(page).unwrap();
    assert_eq!(requests.request_presented(page), Err(RequestError::Busy));
    assert_eq!(requests.observe(&snap), None);
    assert_eq!(model.apply_warning_command(cmd, 101).accepted, cmd.rules);
    assert_eq!(requests.observe(&model.snapshot()), Some(WarningFeedback::Accepted));
    assert_eq!(requests.observe(&model.snapshot()), None);
    let _ = requests.request_presented(page).unwrap();
    let replacement = AcquisitionModel::demo_configured(&c);
    assert_eq!(
        requests.observe(&replacement.snapshot()),
        Some(WarningFeedback::Rejected)
    );
    assert_eq!(requests.pending(), None);
    assert_eq!(requests.observe(&model.snapshot()), None);
}

/// A queued newer frame cannot expand the completed-page watermark used to acknowledge a reused rule bit.
#[test]
fn old_completed_page_cannot_ack_new_hidden_episode_with_same_bit() {
    use dashboard_host_validation::dashboard::Overlay;
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::pages::Page;
    use dashboard_host_validation::status_led::{PresentedLed, PresentedScene};
    use dashboard_host_validation::view_state::WarningPager;
    let c = config(true, 5);
    let mut m = AcquisitionModel::demo_configured(&c);
    sample(&mut m, 3., 0);
    sample(&mut m, 3., 100);
    let mut pager = WarningPager::new();
    let snapshot = m.snapshot();
    let old = PresentedScene::capture(
        &c,
        &snapshot,
        Page::Dashboard,
        1,
        pager.select(&c, &snapshot, 1, 100, true).map(Overlay::warnings),
        100,
    );
    let mut shown = PresentedLed::new();
    let first = FrameToken {
        buffer: BufferId::First,
        sequence: 1,
    };
    assert!(shown.submit(first, old));
    assert!(shown.complete(first));
    sample(&mut m, 0., 200);
    sample(&mut m, 0., 300);
    sample(&mut m, 3., 400);
    sample(&mut m, 3., 500);
    let snapshot = m.snapshot();
    let next = PresentedScene::capture(
        &c,
        &snapshot,
        Page::Dashboard,
        1,
        pager.select(&c, &snapshot, 1, 500, true).map(Overlay::warnings),
        500,
    );
    let second = FrameToken {
        buffer: BufferId::Second,
        sequence: 2,
    };
    assert!(shown.submit(second, next));
    let mut requests = WarningRequests::new();
    let command = requests.request_presented(shown.warning()).unwrap();
    assert_eq!(command.observed_event_serial, old.warning.event_serial);
    let result = m.apply_warning_command(command, 501);
    assert_eq!((result.accepted, result.rejected), (0, 1));
    assert!(!m.snapshot().warning_eligibility(index(0), 501).acknowledged);
    assert!(shown.complete(second));
    assert_ne!(shown.warning().event_serial, command.observed_event_serial);
}
