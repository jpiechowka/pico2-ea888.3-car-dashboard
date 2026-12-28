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
//! Firmware control wiring source guards plus shared dispatcher/LED completion regressions.
use dashboard_config::{ControlAction, ControlMap};
use dashboard_core::control_session::ControlSession;
use dashboard_core::controls::ControlGestures;
use dashboard_core::input_model::EncoderBatch;
use dashboard_core::input_trace::Observation;
use dashboard_core::logging::{LogStore, log_warning_rejection};

/// Navigation hints match executable dispatcher routes while excluding protected Y hold and self/incompatible actions.
#[test]
fn navigation_hints_follow_current_page_actions_and_never_advertise_reserved_or_self_routes() {
    use dashboard_config::{ButtonId, ControlPage};
    use dashboard_core::controls::navigation_hint;
    let mut map = ControlMap::default();
    for (page, want) in [
        (ControlPage::Dashboard, "Y tap:Debug | Y hold 2s:Dash/Full"),
        (ControlPage::Debug, "Y tap:Logs | Y hold 2s:Dash/Full"),
        (ControlPage::Logs, "Y tap:Dash | Y hold 2s:Dash/Full"),
    ] {
        assert_eq!(navigation_hint(&map, page, page.next()).as_str(), want);
    }
    let page = ControlPage::Debug;
    let screen = &mut map.screens[page.index()];
    screen.buttons[ButtonId::YGp15.index()].tap = ControlAction::Debug;
    screen.buttons[ButtonId::AGp12.index()].hold = ControlAction::Logs;
    assert_eq!(
        navigation_hint(&map, page, ControlPage::Logs).as_str(),
        "A hold:Logs | Y hold 2s:Dash/Full"
    );
    let c = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    let mut session = ControlSession::new(&c, FpsMode::Off, false);
    let logs = LogStore::<NoopRawMutex>::new();
    let mut batch = dashboard_core::controls::ControlBatch::default();
    batch
        .actions
        .push(dashboard_core::controls::ControlEvent {
            button: ButtonId::YGp15,
            action: ControlAction::Debug,
            observation: Observation::new(0, 0).unwrap(),
        })
        .unwrap();
    assert!(
        session
            .apply(&c, &map, batch, EncoderBatch::default(), &logs, 0)
            .navigation
            .page
    );
    let mut gestures = ControlGestures::new();
    for (pressed, now) in [
        ([false; 4], 1),
        ([true, false, false, false], 100),
        ([true, false, false, false], 150),
        ([true, false, false, false], 900),
    ] {
        let batch = gestures.update(&map, session.page(), pressed, now);
        assert_eq!(
            session
                .apply(&c, &map, batch, EncoderBatch::default(), &logs, now)
                .navigation
                .page,
            now == 900
        );
    }
    assert_eq!(
        session.page(),
        ControlPage::Logs,
        "advertised hold reaches the real dispatcher destination"
    );
    let screen = &mut map.screens[page.index()];
    screen.buttons[ButtonId::AGp12.index()].hold = ControlAction::NextView; // incompatible
    screen.buttons[ButtonId::YGp15.index()].hold = ControlAction::Logs; // recovery is protected, even for raw inspection
    screen.encoder_click = ControlAction::Logs;
    assert_eq!(
        navigation_hint(&map, page, ControlPage::Logs).as_str(),
        "Enc tap:Logs | Y hold 2s:Dash/Full"
    );
    map.screens[page.index()].encoder_click = ControlAction::Debug;
    assert_eq!(
        navigation_hint(&map, page, ControlPage::Logs).as_str(),
        "Y hold 2s:Dash/Full"
    );
    map.screens[page.index()].buttons[ButtonId::BGp13.index()].tap = ControlAction::PreviousScreen;
    assert_eq!(
        navigation_hint(&map, page, ControlPage::Logs).as_str(),
        "B tap:Dash | Y hold 2s:Dash/Full"
    );
}

/// Rejected acknowledgment from a replaced acquisition run logs once when consumed, without creating a protected fault.
#[test]
fn warning_rejection_is_logged_once_at_the_consumed_result_edge() {
    use dashboard_core::acquisition::AcquisitionModel;
    use dashboard_core::status_led::PresentedWarning;
    use dashboard_core::warning_state::WarningRequests;
    let logs = LogStore::<NoopRawMutex>::new();
    let mut requests = WarningRequests::new();
    let original = AcquisitionModel::new();
    assert_eq!(
        requests
            .request_presented(PresentedWarning {
                run_id: original.snapshot().warning_run_id().unwrap(),
                event_serial: 1,
                rules: 1,
            })
            .unwrap()
            .rules,
        1
    );
    let replacement = AcquisitionModel::new();
    let feedback = requests.observe(&replacement.snapshot()).unwrap();
    assert!(log_warning_rejection(&logs, feedback, 1));
    assert!(requests.observe(&replacement.snapshot()).is_none());
    assert_eq!(logs.window(None).unwrap().entries.len(), 1);
    assert!(logs.fault().is_none());
}
use dashboard_core::pages::Page;
use dashboard_core::render::FpsMode;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;

/// Source wiring retains one session, timestamps after encoder consumption and two explicit frame-completion callbacks.
#[test]
fn firmware_owns_one_session_and_samples_time_after_encoder_batch() {
    let source = include_str!("../../firmware/pico2/src/main.rs");
    assert!(source.contains("let mut session = ControlSession::new"));
    assert!(!source.contains("process_buttons("));
    let pressed = source.find("let pressed = [btn_a.is_low()").unwrap();
    let batch = source[pressed..].find("ENCODER_EVENTS.take_observed()").unwrap();
    let time = source[pressed..].find("let input_ms = Instant::now()").unwrap();
    let apply = source[pressed..].find("session.apply(").unwrap();
    assert!(batch < time && time < apply);
    assert!(source.contains("gestures.reset();"));
    assert!(source.contains("ENCODER_EVENTS.clear();"));
    assert!(source.contains("session.statistics_acknowledged("));
    assert_eq!(
        source
            .split_whitespace()
            .collect::<String>()
            .matches("session.backlight_mut().frame_completed(")
            .count(),
        2
    );
}

/// Navigation consumes its own input and discards same-batch encoder/old holds; maintenance reset cannot leak held
/// recovery.
#[test]
fn physical_transition_discards_encoder_and_old_release_then_maintenance_disarms() {
    let c = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    let map = ControlMap::default();
    let logs = LogStore::<NoopRawMutex>::new();
    let mut session = ControlSession::new(&c, FpsMode::Off, false);
    let mut gestures = ControlGestures::new();
    let mut tick = |pressed, now, encoder| {
        let buttons = gestures.update(&map, session.page(), pressed, now);
        session.apply(&c, &map, buttons, encoder, &logs, now)
    };
    assert!(!tick([false; 4], 0, EncoderBatch::default()).navigation.page);
    assert!(
        !tick([true, false, false, true], 100, EncoderBatch::default())
            .navigation
            .page
    );
    assert!(
        !tick([true, false, false, true], 150, EncoderBatch::default())
            .navigation
            .page
    );
    assert!(
        !tick([true, false, false, false], 200, EncoderBatch::default())
            .navigation
            .page
    );
    let effect = tick(
        [true, false, false, false],
        250,
        EncoderBatch {
            delta: 3,
            presses: 2,
            motion: Some(Observation {
                observed_us: 240000,
                accepted_us: 250000,
                events: 3,
            }),
            button: Some(Observation {
                observed_us: 240000,
                accepted_us: 250000,
                events: 2,
            }),
        },
    );
    assert!(effect.navigation.page);
    assert_eq!(effect.observations.unwrap().events, 1);
    assert_eq!(effect.ignored, 5);
    drop(tick);
    assert_eq!(session.page(), Page::Debug);
    assert_eq!(session.view_id(), c.config().boot_view);
    assert_eq!(session.backlight().compare(), 10000);
    assert!(!session.boost_psi());
    assert!(session.popup().is_none());
    for (pressed, now) in [([true, false, false, false], 300), ([false; 4], 400), ([false; 4], 450)] {
        let b = gestures.update(&map, session.page(), pressed, now);
        assert!(b.actions.is_empty());
        assert!(
            !session
                .apply(&c, &map, b, EncoderBatch::default(), &logs, now)
                .navigation
                .page
        );
    }
    gestures.reset();
    for (pressed, now) in [
        ([false, false, false, true], 500),
        ([false, false, false, true], 3000),
        ([false; 4], 3100),
        ([false; 4], 3150),
    ] {
        let b = gestures.update(&map, session.page(), pressed, now);
        assert!(b.actions.is_empty());
        assert!(b.recovery.is_none());
        let e = session.apply(&c, &map, b, EncoderBatch::default(), &logs, now);
        assert!(!e.navigation.page && !e.recovered);
    }
    assert_eq!(session.page(), Page::Debug);
}

/// A reset acknowledgment received after leaving Dashboard clears its pending identity without displaying late success
/// feedback.
#[test]
fn reset_acknowledgment_after_navigation_clears_pending_without_late_popup() {
    let c = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    let map = ControlMap::default();
    let logs = LogStore::<NoopRawMutex>::new();
    let mut s = ControlSession::new(&c, FpsMode::Off, false);
    let mut g = ControlGestures::new();
    let mut requests = dashboard_core::acquisition::ResetRequests::default();
    let mut requested = 0;
    for (p, t) in [
        ([false; 4], 0),
        ([false, true, false, false], 100),
        ([false, true, false, false], 150),
        ([false; 4], 200),
        ([false; 4], 250),
    ] {
        let b = g.update(&map, s.page(), p, t);
        let e = s.apply(&c, &map, b, EncoderBatch::default(), &logs, t);
        if t == 250 {
            assert!(e.reset_requested);
            requested = requests.request();
        }
    }
    assert!(s.popup().is_none());
    let mut b = dashboard_core::controls::ControlBatch::default();
    b.actions
        .push(dashboard_core::controls::ControlEvent {
            button: dashboard_config::ButtonId::YGp15,
            action: ControlAction::Debug,
            observation: Observation::new(300000, 300000).unwrap(),
        })
        .unwrap();
    assert!(
        s.apply(&c, &map, b, EncoderBatch::default(), &logs, 300)
            .navigation
            .page
    );
    assert!(s.popup().is_none());
    assert!(!requests.acknowledge(requested - 1));
    assert!(s.popup().is_none());
    assert!(requests.acknowledge(requested));
    s.statistics_acknowledged(350);
    assert!(s.popup().is_none());
    let b = dashboard_core::controls::ControlBatch {
        recovery: Observation::new(400000, 400000),
        ..Default::default()
    };
    assert!(s.apply(&c, &map, b, EncoderBatch::default(), &logs, 400).recovered);
    assert!(!requests.acknowledge(requested));
    s.statistics_acknowledged(450);
    assert!(s.popup().is_none());
}

/// Return whether the parsed warning static in `source` has the required type.
/// Whitespace and trailing commas are immaterial. A comment or another
/// binding with the same generic type must never satisfy this guard.
fn warning_channel_is_bounded(source: &str) -> bool {
    use syn::{GenericArgument, Item, PathArguments, Type};

    let Ok(file) = syn::parse_file(source) else {
        return false;
    };
    let mut channels = file.items.iter().filter_map(|item| {
        let Item::Static(declaration) = item else { return None };
        (declaration.ident == "WARNING_COMMANDS").then_some(declaration)
    });
    let (Some(channel), None) = (channels.next(), channels.next()) else {
        return false;
    };
    let Type::Path(ty) = channel.ty.as_ref() else {
        return false;
    };
    let Some(segment) = ty.path.segments.first() else {
        return false;
    };
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return false;
    };
    let mut args = arguments.args.iter();
    let (
        Some(GenericArgument::Type(Type::Path(mutex))),
        Some(GenericArgument::Type(Type::Path(command))),
        Some(GenericArgument::Const(syn::Expr::Lit(capacity))),
        None,
    ) = (args.next(), args.next(), args.next(), args.next())
    else {
        return false;
    };
    let mut path = command.path.segments.iter();
    matches!(channel.mutability, syn::StaticMutability::None)
        && ty.qself.is_none()
        && ty.path.leading_colon.is_none()
        && ty.path.segments.len() == 1
        && segment.ident == "Channel"
        && mutex.qself.is_none()
        && mutex.path.is_ident("CriticalSectionRawMutex")
        && command.qself.is_none()
        && command.path.leading_colon.is_none()
        && ["dashboard_pico2", "warning_state", "WarningCommand"]
            .iter()
            .all(|expected| {
                path.next()
                    .is_some_and(|s| s.ident == *expected && s.arguments.is_none())
            })
        && path.next().is_none()
        && matches!(&capacity.lit, syn::Lit::Int(n) if n.suffix().is_empty() && n.base10_digits() == "1")
}

/// Comments, a different payload, duplicate owners and larger queues must fail the source guard.
#[test]
fn warning_channel_rejects_misleading_source_and_wrong_capacity() {
    let source = "static WARNING_COMMANDS: Channel<CriticalSectionRawMutex, \
                  dashboard_pico2::warning_state::WarningCommand, 1> = Channel::new();";
    assert!(warning_channel_is_bounded(source));
    for rejected in [
        format!("// {source}"),
        format!("{source}\n{source}"),
        source.replace(", 1>", ", 2>"),
        source.replace("WarningCommand", "Other"),
        source.replace("CriticalSectionRawMutex", "NoopRawMutex"),
        source.replace("static ", "static mut "),
        source.replace("WARNING_COMMANDS", "REPLACEMENT"),
    ] {
        assert!(!warning_channel_is_bounded(&rejected), "unexpected queue: {rejected}");
    }
}

/// Return true only if `source` performs input, conditional acknowledgment and
/// timed expiry in that order. Resolve the actual binding of the optional
/// command so a local rename cannot break the guard or authorize the wrong argument.
fn warning_step_is_ordered(source: &str) -> bool {
    use syn::{Expr, ImplItem, Item, Pat, Stmt};

    /// Return true for an unqualified local `name` in `expr`, excluding lookalike paths.
    fn local(
        expr: &Expr,
        name: &str,
    ) -> bool {
        matches!(expr, Expr::Path(path) if path.qself.is_none() && path.path.is_ident(name))
    }
    /// Return the method expression for one unconditional semicolon-terminated `statement`.
    fn call(statement: &Stmt) -> Option<&syn::ExprMethodCall> {
        let Stmt::Expr(Expr::MethodCall(value), Some(_)) = statement else {
            return None;
        };
        Some(value)
    }
    let Ok(file) = syn::parse_file(source) else {
        return false;
    };
    let mut candidates = file
        .items
        .iter()
        .filter_map(|item| {
            let Item::Impl(block) = item else {
                return None;
            };
            let syn::Type::Path(owner) = block.self_ty.as_ref() else {
                return None;
            };
            (block.trait_.is_none() && owner.path.segments.last().is_some_and(|part| part.ident == "Vehicle"))
                .then_some(block)
        })
        .flat_map(|block| &block.items)
        .filter_map(|item| {
            let ImplItem::Fn(method) = item else { return None };
            (method.sig.ident == "step_with_warning").then_some(&method.block)
        });
    let (Some(body), None) = (candidates.next(), candidates.next()) else {
        return false;
    };
    let [first, Stmt::Expr(Expr::If(condition), _), last] = body.stmts.as_slice() else {
        return false;
    };
    let (Some(input), Some(tick)) = (call(first), call(last)) else {
        return false;
    };
    let Expr::Let(binding) = condition.cond.as_ref() else {
        return false;
    };
    let Pat::TupleStruct(case) = binding.pat.as_ref() else {
        return false;
    };
    let Some(Pat::Ident(variable)) = case.elems.first() else {
        return false;
    };
    let Some(Stmt::Local(receipt)) = condition.then_branch.stmts.first() else {
        return false;
    };
    let Some(init) = &receipt.init else {
        return false;
    };
    let Expr::MethodCall(apply) = init.expr.as_ref() else {
        return false;
    };
    let Expr::Field(session) = tick.receiver.as_ref() else {
        return false;
    };
    let mut inputs = input.args.iter();
    let mut arguments = apply.args.iter();
    input.method == "step_inputs"
        && local(&input.receiver, "self")
        && inputs.next().is_some_and(|arg| local(arg, "cx"))
        && inputs.next().is_some_and(|arg| local(arg, "now"))
        && inputs.next().is_none()
        && condition.else_branch.is_none()
        && local(&binding.expr, "command")
        && case.path.is_ident("Some")
        && case.elems.len() == 1
        && variable.subpat.is_none()
        && apply.method == "apply_warning_command"
        && local(&apply.receiver, "self")
        && arguments.next().is_some_and(
            |arg| matches!(arg, Expr::Path(path) if path.qself.is_none() && path.path.is_ident(&variable.ident)),
        )
        && arguments.next().is_some_and(|arg| local(arg, "now"))
        && arguments.next().is_none()
        && tick.method == "tick_measurements"
        && local(&session.base, "self")
        && matches!(&session.member, syn::Member::Named(field) if field == "session")
        && tick.args.len() == 1
        && tick.args.first().is_some_and(|arg| local(arg, "now"))
}

/// Reject a stale argument, a false tick or text in comments as command-order evidence.
///
/// # Panics
/// Fails if renaming a local breaks verification or a malformed producer is accepted.
#[test]
fn warning_step_requires_the_extracted_command_and_real_order() {
    let source = "impl Vehicle {
        pub fn step_with_warning(&mut self, cx: Cx, now: u64, command: Option<WarningCommand>) {
            self.step_inputs(cx, now);
            if let Some(selected) = command {
                let receipt = self.apply_warning_command(selected, now);
            }
            self.session.tick_measurements(now);
        }
    }";
    assert!(warning_step_is_ordered(source), "unchanged producer order");
    assert!(
        warning_step_is_ordered(&source.replace("selected", "event")),
        "independent local name"
    );
    for broken in [
        source.replace("command(selected,", "command(old,"),
        source.replace("= command", "= previous"),
        source.replace("self.step_inputs(cx, now);", "/* self.step_inputs(cx, now); */"),
        source.replace(
            "self.session.tick_measurements(now);",
            "self.other.tick_measurements(now);",
        ),
        source
            .replace("self.step_inputs(cx, now);", "self.session.tick_measurements(now);")
            .replace(
                "self.session.tick_measurements(now);\n        }",
                "self.step_inputs(cx, now);\n        }",
            ),
        format!("{source}\n{source}"),
    ] {
        assert!(
            !warning_step_is_ordered(&broken),
            "accepted malformed producer {broken}"
        );
    }
}

/// Source guards keep warning commands separate from reset, bound them to one slot, and apply after inputs before timer
/// ticks.
///
/// # Panics
/// Fails if the event channels, sequence, session hooks or completion filters drift.
#[test]
fn warning_route_is_separate_capacity_one_and_applies_after_inputs_before_tick() {
    let main = include_str!("../../firmware/pico2/src/main.rs");
    let acquisition = include_str!("../../firmware/pico2/src/tasks/acquisition.rs");
    let service = include_str!("../../crates/dashboard-core/src/diagnostics/service.rs");
    assert!(
        warning_channel_is_bounded(acquisition),
        "verify the warning command declaration"
    );
    assert!(acquisition.contains("RESET_STATISTICS: Signal<CriticalSectionRawMutex, u64>"));
    assert!(
        main.find("request_presented(led_presentation.warning())").unwrap()
            < main.find("measurement_receiver.try_changed()").unwrap()
    );
    assert!(main.contains("warning_requests.observe(&measurements)"));
    assert!(main.contains("WARNING_COMMANDS.try_send(command)"));
    assert!(!service.contains("self.session.tick(now)"));
    assert!(!service.contains("self.session.poll(now)"));
    assert!(
        warning_step_is_ordered(service),
        "inputs, matched command, then measurement expiry"
    );
    assert!(acquisition.contains("model.step_with_warning(cx, now, WARNING_COMMANDS.try_receive().ok())"));
    let start = acquisition.find("model.ingest_batch").unwrap();
    let code = &acquisition[start..];
    assert!(code.find("model.ingest_batch").unwrap() < code.find("model.apply_warning_command(command, now)").unwrap());
    assert!(code.find("model.apply_warning_command(command, now)").unwrap() < code.find("model.tick(now)").unwrap());
}

/// Completed diagnostic presentation controls LED eligibility until the matching Dashboard return completes; wrong
/// tokens do nothing.
#[test]
fn completed_diagnostic_scene_and_pending_return_use_the_same_led_owner() {
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    use dashboard_core::status_led::{LedController, LedDuty, PresentedLed, PresentedScene};
    let mut settings = dashboard_config::LedSettings {
        on_debug: true.into(),
        ..Default::default()
    };
    settings.warning.kind = dashboard_config::LedPatternKind::Solid;
    let mut presented = PresentedLed::new();
    let mut led = LedController::new();
    let token = |sequence| {
        FrameToken {
            buffer: BufferId::First,
            sequence,
        }
    };
    let debug = PresentedScene {
        page: Page::Debug,
        eligible: true,
        ..PresentedScene::EMPTY
    };
    assert!(presented.submit(token(1), debug));
    assert_eq!(
        led.update(&settings, presented.visible(), true, 0, false),
        LedDuty {
            red: 0,
            green: 10000,
            blue: 0
        }
    );
    assert!(presented.complete(token(1)));
    assert_eq!(led.update(&settings, presented.visible(), true, 1, false).red, 10000);
    assert!(presented.submit(token(2), PresentedScene::EMPTY));
    assert!(!presented.complete(token(3)));
    assert_eq!(led.update(&settings, presented.visible(), true, 2, false).red, 10000);
    assert!(presented.complete(token(2)));
    assert_eq!(led.update(&settings, presented.visible(), true, 3, false).green, 10000);
}
