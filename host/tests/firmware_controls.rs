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

/// Run the actual build-script filter selection tests on Windows and CI hosts.
#[cfg(test)]
#[path = "../../firmware/pico2/defmt_checks.rs"]
pub mod defmt_checks;

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check source wiring and drive the same dispatcher with physical input batches.
    use dashboard_config::{ControlAction, ControlMap};
    use dashboard_core::acquisition::ResetRequests;
    use dashboard_core::control_session::ControlSession;
    use dashboard_core::controls::{ControlBatch, ControlEvent, ControlGestures};
    use dashboard_core::input_model::EncoderBatch;
    use dashboard_core::input_trace::Observation;
    use dashboard_core::logging::{LogStore, log_warning_rejection};

    use super::checks::{Checked as _, check, check_eq};

    /// Navigation hints match executable dispatcher routes while excluding protected Y hold and self/incompatible
    /// actions.
    ///
    /// # Errors
    /// Returns an error on a navigation hint inconsistent with the dispatcher or protected recovery.
    #[test]
    fn navigation_hints_follow_current_page_actions_and_never_advertise_reserved_or_self_routes() -> Result<(), String>
    {
        use dashboard_config::{ButtonId, ControlPage};
        use dashboard_core::controls::navigation_hint;
        let mut map = ControlMap::default();
        for (page, want) in [
            (ControlPage::Dashboard, "Y tap:Debug | Y hold 2s:Dash/Full"),
            (ControlPage::Debug, "Y tap:Logs | Y hold 2s:Dash/Full"),
            (ControlPage::Logs, "Y tap:Dash | Y hold 2s:Dash/Full"),
        ] {
            check_eq!(navigation_hint(&map, page, page.next()).as_str(), want);
        }
        let page = ControlPage::Debug;
        let screen = map.screens.get_mut(page.index()).checked()?;
        screen.buttons.get_mut(ButtonId::YGp15.index()).checked()?.tap = ControlAction::Debug;
        screen.buttons.get_mut(ButtonId::AGp12.index()).checked()?.hold = ControlAction::Logs;
        check_eq!(
            navigation_hint(&map, page, ControlPage::Logs).as_str(),
            "A hold:Logs | Y hold 2s:Dash/Full"
        );
        let validated = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let mut session = ControlSession::new(&validated, FpsMode::Off, false);
        let logs = LogStore::<NoopRawMutex>::new();
        let mut first_press = ControlBatch::default();
        first_press
            .actions
            .push(ControlEvent {
                button: ButtonId::YGp15,
                action: ControlAction::Debug,
                observation: Observation::new(0, 0).checked()?,
            })
            .checked()?;
        check!(
            session
                .apply(&validated, &map, first_press, EncoderBatch::default(), &logs, 0)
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
            check_eq!(
                session
                    .apply(&validated, &map, batch, EncoderBatch::default(), &logs, now)
                    .navigation
                    .page,
                now == 900
            );
        }
        check_eq!(
            session.page(),
            ControlPage::Logs,
            "advertised hold reaches the real dispatcher destination"
        );
        let conflicting = map.screens.get_mut(page.index()).checked()?;
        conflicting.buttons.get_mut(ButtonId::AGp12.index()).checked()?.hold = ControlAction::NextView; // incompatible
        conflicting.buttons.get_mut(ButtonId::YGp15.index()).checked()?.hold = ControlAction::Logs; // recovery is protected, even for raw inspection
        conflicting.encoder_click = ControlAction::Logs;
        check_eq!(
            navigation_hint(&map, page, ControlPage::Logs).as_str(),
            "Enc tap:Logs | Y hold 2s:Dash/Full"
        );
        map.screens.get_mut(page.index()).checked()?.encoder_click = ControlAction::Debug;
        check_eq!(
            navigation_hint(&map, page, ControlPage::Logs).as_str(),
            "Y hold 2s:Dash/Full"
        );
        map.screens
            .get_mut(page.index())
            .checked()?
            .buttons
            .get_mut(ButtonId::BGp13.index())
            .checked()?
            .tap = ControlAction::PreviousScreen;
        check_eq!(
            navigation_hint(&map, page, ControlPage::Logs).as_str(),
            "B tap:Dash | Y hold 2s:Dash/Full"
        );
        Ok(())
    }

    /// Rejected acknowledgment from a replaced acquisition run logs once when consumed, without creating a protected
    /// fault.
    ///
    /// # Errors
    /// Returns an error on a rejected warning logged more than once or by the wrong owner.
    #[test]
    fn warning_rejection_is_logged_once_at_the_consumed_result_edge() -> Result<(), String> {
        use dashboard_core::acquisition::AcquisitionModel;
        use dashboard_core::status_led::PresentedWarning;
        use dashboard_core::warning_state::WarningRequests;
        let logs = LogStore::<NoopRawMutex>::new();
        let mut requests = WarningRequests::new();
        let original = AcquisitionModel::new();
        check_eq!(
            requests
                .request_presented(PresentedWarning {
                    run_id: original.snapshot().warning_run_id().checked()?,
                    event_serial: 1,
                    rules: 1,
                })
                .checked()?
                .rules,
            1
        );
        let replacement = AcquisitionModel::new();
        let feedback = requests.observe(&replacement.snapshot()).checked()?;
        check!(log_warning_rejection(&logs, feedback, 1));
        check!(requests.observe(&replacement.snapshot()).is_none());
        check_eq!(logs.window(None).checked()?.entries.len(), 1);
        check!(logs.fault().is_none());
        Ok(())
    }
    use dashboard_core::pages::Page;
    use dashboard_core::render::FpsMode;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    /// Source wiring retains one session, timestamps after encoder consumption and two explicit frame-completion
    /// callbacks.
    ///
    /// # Errors
    /// Returns an error on an unexpected session owner or a timestamp sampled in the wrong order.
    #[test]
    fn firmware_owns_one_session_and_samples_time_after_encoder_batch() -> Result<(), String> {
        let main = include_str!("../../firmware/pico2/src/main.rs");
        let source = include_str!("../../firmware/pico2/src/runtime.rs");
        check_eq!(source.matches("ControlSession::new(").count(), 1);
        check!(!main.contains("ControlSession::new("));
        check!(!main.contains("process_buttons("));
        check!(!source.contains("process_buttons("));
        let pressed = source.find("let pressed = [").checked()?;
        check!(
            source
                .get(pressed..)
                .checked()?
                .trim_start_matches("let pressed = [")
                .trim_start()
                .starts_with("self.btn_a.is_low()")
        );
        let batch = source
            .get(pressed..)
            .checked()?
            .find("ENCODER_EVENTS.take_observed()")
            .checked()?;
        let time = source
            .get(pressed..)
            .checked()?
            .find("let input_ms = Instant::now()")
            .checked()?;
        let apply = source.get(pressed..).checked()?.find("session.apply(").checked()?;
        check!(batch < time && time < apply);
        check!(source.contains("gestures.reset();"));
        check!(source.contains("ENCODER_EVENTS.clear();"));
        check!(source.contains("session.statistics_acknowledged("));
        check_eq!(
            source
                .split_whitespace()
                .collect::<String>()
                .matches("session.backlight_mut().frame_completed(expected,")
                .count(),
            1
        );
        // Both transfer modes commit the same matching completion exactly once.
        check_eq!(main.matches("state.complete(").count(), 2);
        check!(main.contains("state.complete(expected).await"));
        check!(main.contains("state.complete(token).await"));
        Ok(())
    }

    /// Navigation consumes its own input and discards same-batch encoder/old holds; maintenance reset cannot leak held
    /// recovery.
    ///
    /// # Errors
    /// Returns an error on encoder carryover or a stale gesture after physical navigation.
    #[test]
    fn physical_transition_discards_encoder_and_old_release_then_maintenance_disarms() -> Result<(), String> {
        let validated = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let map = ControlMap::default();
        let logs = LogStore::<NoopRawMutex>::new();
        let mut session = ControlSession::new(&validated, FpsMode::Off, false);
        let mut gestures = ControlGestures::new();
        let mut tick = |pressed, now, encoder| {
            let buttons = gestures.update(&map, session.page(), pressed, now);
            session.apply(&validated, &map, buttons, encoder, &logs, now)
        };
        check!(!tick([false; 4], 0, EncoderBatch::default()).navigation.page);
        check!(
            !tick([true, false, false, true], 100, EncoderBatch::default())
                .navigation
                .page
        );
        check!(
            !tick([true, false, false, true], 150, EncoderBatch::default())
                .navigation
                .page
        );
        check!(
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
                    observed_us: 240_000,
                    accepted_us: 250_000,
                    events: 3,
                }),
                button: Some(Observation {
                    observed_us: 240_000,
                    accepted_us: 250_000,
                    events: 2,
                }),
            },
        );
        check!(effect.navigation.page);
        check_eq!(effect.observations.checked()?.events, 1);
        check_eq!(effect.ignored, 5);
        drop(tick);
        check_eq!(session.page(), Page::Debug);
        check_eq!(session.view_id(), validated.config().boot_view);
        check_eq!(session.backlight().compare(), 10000);
        check!(!session.boost_psi());
        check!(session.popup().is_none());
        for (pressed, now) in [([true, false, false, false], 300), ([false; 4], 400), ([false; 4], 450)] {
            let actions = gestures.update(&map, session.page(), pressed, now);
            check!(actions.actions.is_empty());
            check!(
                !session
                    .apply(&validated, &map, actions, EncoderBatch::default(), &logs, now)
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
            let actions = gestures.update(&map, session.page(), pressed, now);
            check!(actions.actions.is_empty());
            check!(actions.recovery.is_none());
            let held = session.apply(&validated, &map, actions, EncoderBatch::default(), &logs, now);
            check!(!held.navigation.page && !held.recovered);
        }
        check_eq!(session.page(), Page::Debug);
        Ok(())
    }

    /// A reset acknowledgment received after leaving Dashboard clears its pending identity without displaying late
    /// success feedback.
    ///
    /// # Errors
    /// Returns an error on a reset receipt that fails to clear pending state after navigation.
    #[test]
    fn reset_acknowledgment_after_navigation_clears_pending_without_late_popup() -> Result<(), String> {
        let validated = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let map = ControlMap::default();
        let logs = LogStore::<NoopRawMutex>::new();
        let mut controls = ControlSession::new(&validated, FpsMode::Off, false);
        let mut inputs = ControlGestures::new();
        let mut requests = ResetRequests::default();
        let mut requested = 0;
        for (levels, timestamp) in [
            ([false; 4], 0),
            ([false, true, false, false], 100),
            ([false, true, false, false], 150),
            ([false; 4], 200),
            ([false; 4], 250),
        ] {
            let actions = inputs.update(&map, controls.page(), levels, timestamp);
            let effect = controls.apply(&validated, &map, actions, EncoderBatch::default(), &logs, timestamp);
            if timestamp == 250 {
                check!(effect.reset_requested);
                requested = requests.request();
            }
        }
        check!(controls.popup().is_none());
        let mut actions = ControlBatch::default();
        actions
            .actions
            .push(ControlEvent {
                button: dashboard_config::ButtonId::YGp15,
                action: ControlAction::Debug,
                observation: Observation::new(300_000, 300_000).checked()?,
            })
            .checked()?;
        check!(
            controls
                .apply(&validated, &map, actions, EncoderBatch::default(), &logs, 300)
                .navigation
                .page
        );
        check!(controls.popup().is_none());
        check!(!requests.acknowledge(requested - 1));
        check!(controls.popup().is_none());
        check!(requests.acknowledge(requested));
        controls.statistics_acknowledged(350);
        check!(controls.popup().is_none());
        let recovery = ControlBatch {
            recovery: Observation::new(400_000, 400_000),
            ..Default::default()
        };
        check!(
            controls
                .apply(&validated, &map, recovery, EncoderBatch::default(), &logs, 400)
                .recovered
        );
        check!(!requests.acknowledge(requested));
        controls.statistics_acknowledged(450);
        check!(controls.popup().is_none());
        Ok(())
    }

    /// Return whether the parsed warning static in `source` has the required type.
    ///
    /// Whitespace and trailing commas are immaterial. A comment or another
    /// binding with the same generic type must never satisfy this guard.
    fn warning_channel_is_bounded(source: &str) -> bool {
        use syn::{GenericArgument, Item, PathArguments, Type, UseTree};

        let Ok(file) = syn::parse_file(source) else {
            return false;
        };
        // The channel now uses the imported module. A same-named local
        // module or a renamed import cannot establish the payload identity.
        let imported = file.items.iter().any(|item| {
            let Item::Use(import) = item.clone() else { return false };
            let UseTree::Path(path) = import.tree else {
                return false;
            };
            let UseTree::Group(group) = *path.tree else {
                return false;
            };
            import.attrs.is_empty()
                && path.ident == "dashboard_pico2"
                && group
                    .items
                    .into_iter()
                    .any(|member| matches!(member, UseTree::Name(name) if name.ident == "warning_state"))
        });
        let mut channels = file.items.into_iter().filter_map(|item| {
            let Item::Static(declaration) = item else { return None };
            (declaration.ident == "WARNING_COMMANDS").then_some(declaration)
        });
        let (Some(channel), None) = (channels.next(), channels.next()) else {
            return false;
        };
        let Type::Path(ty) = *channel.ty else {
            return false;
        };
        if ty.path.segments.len() != 1 {
            return false;
        }
        let Some(segment) = ty.path.segments.into_iter().next() else {
            return false;
        };
        let PathArguments::AngleBracketed(arguments) = segment.arguments else {
            return false;
        };
        let mut args = arguments.args.into_iter();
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
            && segment.ident == "Channel"
            && mutex.qself.is_none()
            && mutex.path.is_ident("CriticalSectionRawMutex")
            && command.qself.is_none()
            && command.path.leading_colon.is_none()
            && imported
            && ["warning_state", "WarningCommand"].iter().all(|expected| {
                path.next()
                    .is_some_and(|part| part.ident == *expected && part.arguments.is_none())
            })
            && path.next().is_none()
            && matches!(&capacity.lit, syn::Lit::Int(n) if n.suffix().is_empty() && n.base10_digits() == "1")
    }

    /// Comments, a different payload, duplicate owners and larger queues must fail the source guard.
    ///
    /// # Panics
    /// Fails if the guard accepts comments or an incorrectly sized queue.
    #[test]
    fn warning_channel_rejects_misleading_source_and_wrong_capacity() {
        let source = "use dashboard_pico2::{warning_state}; static WARNING_COMMANDS: Channel<CriticalSectionRawMutex, \
                      warning_state::WarningCommand, 1> = Channel::new();";
        assert!(warning_channel_is_bounded(source));
        for rejected in [
            format!("// {source}"),
            format!("{source}\n{source}"),
            source.replace(", 1>", ", 2>"),
            source.replace("WarningCommand", "Other"),
            source.replace("dashboard_pico2", "other"),
            source.replace("{warning_state}", "{other as warning_state}"),
            source.replace("use dashboard_pico2::{warning_state}; ", ""),
            source.replace("CriticalSectionRawMutex", "NoopRawMutex"),
            source.replace("static ", "static mut "),
            source.replace("WARNING_COMMANDS", "REPLACEMENT"),
        ] {
            assert!(!warning_channel_is_bounded(&rejected), "unexpected queue: {rejected}");
        }
    }

    /// Return true only if `source` performs input, conditional acknowledgment and
    /// timed expiry in that order.
    ///
    /// Resolve the actual binding of the optional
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
        fn call(statement: Stmt) -> Option<syn::ExprMethodCall> {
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
            .into_iter()
            .filter_map(|item| {
                let Item::Impl(block) = item else {
                    return None;
                };
                let syn::Type::Path(owner) = *block.self_ty else {
                    return None;
                };
                (block.trait_.is_none() && owner.path.segments.last().is_some_and(|part| part.ident == "Vehicle"))
                    .then_some(block.items)
            })
            .flatten()
            .filter_map(|item| {
                let ImplItem::Fn(method) = item else { return None };
                (method.sig.ident == "step_with_warning").then_some(method.block)
            });
        let (Some(body), None) = (candidates.next(), candidates.next()) else {
            return false;
        };
        let Ok([first, Stmt::Expr(Expr::If(condition), _), last]) = <[Stmt; 3]>::try_from(body.stmts) else {
            return false;
        };
        let (Some(input), Some(tick)) = (call(first), call(last)) else {
            return false;
        };
        let Expr::Let(binding) = *condition.cond else {
            return false;
        };
        let Pat::TupleStruct(case) = *binding.pat else {
            return false;
        };
        if case.elems.len() != 1 {
            return false;
        }
        let Some(Pat::Ident(variable)) = case.elems.into_iter().next() else {
            return false;
        };
        let mut statements = condition.then_branch.stmts.into_iter();
        let Some(Stmt::Local(receipt)) = statements.next() else {
            return false;
        };
        // Production follows the receipt with an overlap assertion. A second
        // application or any other operation is not part of this sequence.
        if let Some(trailing) = statements.next()
            && (!matches!(trailing, Stmt::Macro(call) if call.mac.path.is_ident("debug_assert_eq"))
                || statements.next().is_some())
        {
            return false;
        }
        let Some(init) = receipt.init else {
            return false;
        };
        let Expr::MethodCall(apply) = *init.expr else {
            return false;
        };
        let Expr::Field(session) = *tick.receiver else {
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
            source.replace(
                "command(selected, now);",
                "command(selected, now); self.apply_warning_command(selected, now);",
            ),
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

    /// Source guards keep warning commands separate from reset, bound them to one slot, and apply after inputs before
    /// timer ticks.
    ///
    /// # Errors
    /// Returns an error on shared reset storage, wrong channel capacity or reordered warning application.
    #[test]
    fn warning_route_is_separate_capacity_one_and_applies_after_inputs_before_tick() -> Result<(), String> {
        let main = include_str!("../../firmware/pico2/src/main.rs");
        let acquisition = include_str!("../../firmware/pico2/src/tasks/acquisition.rs");
        let service = include_str!("../../crates/dashboard-core/src/diagnostics/service.rs");
        check!(
            warning_channel_is_bounded(acquisition),
            "verify the warning command declaration"
        );
        check!(acquisition.contains("RESET_STATISTICS: Signal<CriticalSectionRawMutex, u64>"));
        check!(main.find("state.observe(&mut streams)").checked()? < main.find("state.scene(&observation").checked()?);
        let runtime = include_str!("../../firmware/pico2/src/runtime.rs");
        check!(runtime.find("self.controls();").checked()? < runtime.find("self.accept(streams);").checked()?);
        let (controls, accept) = runtime.split_once("fn accept(").checked()?;
        check!(controls.contains("request_presented(self.led_presentation.warning())"));
        check!(
            accept.find("measurement_receiver.try_changed()").checked()?
                < accept.find("warning_requests.observe(&self.measurements)").checked()?
        );
        check!(accept.contains("WARNING_COMMANDS.try_send(command)"));
        check!(!service.contains("self.session.tick(now)"));
        check!(!service.contains("self.session.poll(now)"));
        check!(
            warning_step_is_ordered(service),
            "inputs, matched command, then measurement expiry"
        );
        check!(acquisition.contains("model.step_with_warning(cx, now, WARNING_COMMANDS.try_receive().ok())"));
        let start = acquisition.find("model.ingest_batch").checked()?;
        let code = acquisition.get(start..).checked()?;
        check!(
            code.find("model.ingest_batch").checked()?
                < code.find("model.apply_warning_command(command, now)").checked()?
        );
        check!(
            code.find("model.apply_warning_command(command, now)").checked()?
                < code.find("model.tick(now)").checked()?
        );
        Ok(())
    }

    /// Completed diagnostic presentation controls LED eligibility until the matching Dashboard return completes; wrong
    /// tokens do nothing.
    ///
    /// # Panics
    /// Fails if LED ownership changes before the matching presentation completes.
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
}
