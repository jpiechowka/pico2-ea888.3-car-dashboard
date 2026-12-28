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
//! Named-view navigation and warning rotation share completed feedback and raw warning state.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Named-view navigation and warning rotation share completed feedback and raw warning state.
    use super::checks::{Checked as _, check, check_eq};
    extern crate alloc;
    use std::{env, fs, path};

    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::backlight::{Backlight, Brightness};
    use dashboard_host_validation::dashboard::Overlay;
    use dashboard_host_validation::pages::Page;
    use dashboard_host_validation::popup::Popup;
    use dashboard_host_validation::view_config::*;
    use dashboard_host_validation::view_state::{ViewSelection, WarningPager};

    use self::alloc::collections;
    use super::redraw;

    /// Returns two validated views with five oil warnings, one-millisecond activation and 500 ms pages.
    /// `mode` selects page capacity; `scope` selects current/all-view eligibility. Fails on fixture invalidity.
    ///
    /// # Errors
    /// Returns an error for a rejected second view, warning rule or paging policy.
    fn config(
        mode: WarningMode,
        scope: WarningScope,
    ) -> Result<ValidatedConfig, String> {
        let mut cfg = default_config();
        cfg.views
            .push(View {
                id: 9,
                name: "Second".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        cfg.warnings = WarningPresentation {
            mode,
            scope,
            page_ms: 500,
        };
        cfg.widgets.clear();
        for i in 0..5_u16 {
            let mut w = default_widget(
                Channel::Oil,
                i.checked_add(1).checked()?,
                if i < 4 { 1 } else { 9 },
                Placement {
                    column: u8::try_from(i).checked()? & 3,
                    row: 0,
                    span: Span::OneByOne,
                },
            );
            w.warning.on_ms = 1;
            w.warning.message = format!("OIL {i}").as_str().try_into().checked()?;
            cfg.widgets.push(w).checked()?;
        }
        validate(cfg).checked()
    }

    /// Extreme rotation wraps without overflow and changes selection only on Dashboard with multiple views.
    ///
    /// # Errors
    /// Returns an error for incorrect wraparound or a view change outside Dashboard.
    #[test]
    fn rotation_wraps_without_overflow_and_respects_diagnostic_pages() -> Result<(), String> {
        let cfg = config(WarningMode::CycleOne, WarningScope::AllViews)?;
        let mut views = ViewSelection::new(&cfg);
        check_eq!(views.id(), 1);
        check!(!views.rotate(&cfg, Page::Logs, 1));
        check!(!views.rotate(&cfg, Page::Debug, 1));
        check!(!views.rotate(&cfg, Page::Dashboard, i32::MIN));
        check!(views.rotate(&cfg, Page::Dashboard, i32::MAX));
        check_eq!(views.id(), 9);
        check!(!views.rotate(&cfg, Page::Debug, -1));
        check_eq!(views.id(), 9);
        check!(views.rotate(&cfg, Page::Dashboard, -1));
        check_eq!(views.id(), 1);
        let one = validate(default_config()).checked()?;
        check!(!ViewSelection::new(&one).rotate(&one, Page::Dashboard, 1));
        Ok(())
    }

    /// Warning pages advance by elapsed time, reset on scope/view changes and reject stale/reversed time.
    ///
    /// # Errors
    /// Returns an error for a paging deadline or scope reset tied to frame count.
    #[test]
    fn warning_pages_cycle_on_time_and_scope_resets_without_frame_counting() -> Result<(), String> {
        for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
            let cfg = config(mode, WarningScope::AllViews)?;
            let mut model = AcquisitionModel::demo_configured(&cfg);
            for at in [0, 1] {
                check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
            }
            let snap = model.snapshot();
            let mut pager = WarningPager::new();
            let first = pager.select(&cfg, &snap, 1, 1, true).checked()?;
            check_eq!(first.lines().first().checked()?.as_str(), "OIL 0");
            check_eq!(first.lines().len(), if mode == WarningMode::CycleOne { 1 } else { 3 });
            for now in [2, 50, 70, 499, 500] {
                check_eq!(pager.select(&cfg, &snap, 1, now, true).checked()?, first);
            }
            let next = pager.select(&cfg, &snap, 1, 501, false).checked()?;
            check_eq!(
                next.lines().first().checked()?.as_str(),
                if mode == WarningMode::CycleOne {
                    "OIL 1"
                } else {
                    "OIL 3"
                }
            );
            check!(!next.blink());
            check!(pager.select(&cfg, &snap, 1, 3002, true).is_none());
            check!(
                pager.select(&cfg, &snap, 1, 3001, true).is_none(),
                "backwards presentation time fails closed"
            );
        }
        let cfg = config(WarningMode::ListThree, WarningScope::CurrentView)?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        for at in [0, 1] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        let mut pager = WarningPager::new();
        check_eq!(
            pager
                .select(&cfg, &model.snapshot(), 9, 1, true)
                .checked()?
                .lines()
                .first()
                .checked()?
                .as_str(),
            "OIL 4"
        );
        check_eq!(
            pager
                .select(&cfg, &model.snapshot(), 1, 2, true)
                .checked()?
                .lines()
                .first()
                .checked()?
                .as_str(),
            "OIL 0"
        );
        Ok(())
    }

    /// Feedback outranks warnings; navigation cancels old Off, while invisible rotation never wakes the display.
    ///
    /// # Errors
    /// Returns an error for an overlay incompatible with feedback, diagnostics or shutdown.
    #[test]
    fn feedback_diagnostics_and_shutdown_have_one_overlay_policy() -> Result<(), String> {
        let cfg = config(WarningMode::CycleOne, WarningScope::AllViews)?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        for at in [0, 1] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        let mut pager = WarningPager::new();
        let warning = pager.select(&cfg, &model.snapshot(), 1, 1, true);
        check!(matches!(
            Overlay::configured_for_page(Page::Dashboard, None, warning),
            Some(Overlay::SingleWarning(_))
        ));
        check_eq!(
            Overlay::configured_for_page(Page::Dashboard, Some(Overlay::Reset), warning),
            Some(Overlay::Reset)
        );
        check_eq!(Overlay::configured_for_page(Page::Debug, None, warning), None);
        check_eq!(
            Overlay::configured_for_page(Page::Logs, Some(Overlay::Reset), warning),
            None
        );
        let mut views = ViewSelection::new(&cfg);
        let mut bl = Backlight::new();
        check!(bl.encoder(Page::Dashboard, 0, 2, 0).press_applied); // Dim then pending Off
        check_eq!(bl.brightness(), Brightness::Off);
        let effect = views.encoder(&cfg, &mut bl, 1, 0, 1);
        check!(effect.motion_applied);
        check!(matches!(effect.popup, Some(Popup::View(..))));
        check_eq!(bl.brightness(), Brightness::Dim);
        // Motion cancels only the previous Off; a click in this batch can start a new one.
        let darken = views.encoder(&cfg, &mut bl, 1, 1, 2);
        check!(matches!(darken.popup, Some(Popup::Brightness(_, Brightness::Off))));
        check_eq!(bl.brightness(), Brightness::Off);
        let popup = darken.popup.checked()?;
        bl.frame_unchanged(2);
        check!(bl.expire_popup(popup, 2002));
        bl.frame_unchanged(2002);
        check_eq!(bl.compare(), 0);
        let invisible = views.encoder(&cfg, &mut bl, 1, 0, 2003);
        check!(
            !invisible.motion_applied,
            "invisible rotation is not a visible input event"
        );
        check_eq!(views.id(), 9);
        check_eq!(bl.compare(), 0, "rotation must not wake a black screen");
        let waking = views.encoder(&cfg, &mut bl, 1, 1, 2004);
        check!(
            !waking.motion_applied,
            "a subsequent wake click cannot retroactively make dark motion visible"
        );
        check!(waking.press_applied);
        check_eq!(bl.brightness(), Brightness::Full);
        Ok(())
    }

    /// Warning-set churn preserves scheduled cursor/deadline and view order while new episodes interrupt.
    ///
    /// # Errors
    /// Returns an error for a reset cursor, shifted deadline or reordered view.
    #[test]
    fn set_churn_preserves_cursor_deadline_and_configured_view_order() -> Result<(), String> {
        let mut draft = config(WarningMode::CycleOne, WarningScope::AllViews)?.config().clone();
        draft.widgets.get_mut(1).checked()?.warning.trigger = 140.;
        draft.widgets.get_mut(1).checked()?.warning.clear = 138.;
        draft.widgets.get_mut(1).checked()?.warning.off_ms = 1;
        // A document may interleave widget records; view order still wins.
        draft.widgets.as_mut_slice().rotate_right(1);
        let cfg = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        let mut pager = WarningPager::new();
        for at in [0, 1] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        check_eq!(
            pager
                .select(&cfg, &model.snapshot(), 1, 1, true)
                .checked()?
                .lines()
                .first()
                .checked()?
                .as_str(),
            "OIL 0"
        );
        for at in [250, 251] {
            check!(model.ingest_batch([1., 135., 95., 80., 30., 700., 13.8, 1.], at));
            check_eq!(
                pager
                    .select(&cfg, &model.snapshot(), 1, at, true)
                    .checked()?
                    .lines()
                    .first()
                    .checked()?
                    .as_str(),
                "OIL 0"
            );
        }
        check_eq!(
            pager
                .select(&cfg, &model.snapshot(), 1, 501, true)
                .checked()?
                .lines()
                .first()
                .checked()?
                .as_str(),
            "OIL 2"
        );
        // New episodes interrupt immediately without replacing the retained rotation cursor.
        for at in [600, 601] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
            check_eq!(
                pager
                    .select(&cfg, &model.snapshot(), 1, at, true)
                    .checked()?
                    .lines()
                    .first()
                    .checked()?
                    .as_str(),
                if at == 600 { "OIL 2" } else { "OIL 0" }
            );
        }
        check_eq!(
            pager
                .select(&cfg, &model.snapshot(), 1, 1001, true)
                .checked()?
                .lines()
                .first()
                .checked()?
                .as_str(),
            "OIL 3"
        );
        Ok(())
    }

    /// Retained warning pixels and RGB phase follow the same completed overlay, never a queued replacement.
    ///
    /// # Errors
    /// Returns an error for an indicator inconsistent with the completed overlay.
    #[test]
    fn multiple_warning_pixels_and_indicator_follow_the_same_completed_overlay() -> Result<(), String> {
        use dashboard_host_validation::configured_scene::Layout;
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::status_led::StatusLed;
        use dashboard_host_validation::vehicle_status::VehicleStatus;
        use dashboard_host_validation::view_state::PopupText;
        use dashboard_host_validation::{AlignedFrame, colors};
        let mut draft = config(WarningMode::ListThree, WarningScope::AllViews)?.config().clone();
        for widget in &mut draft.widgets {
            widget.warning.message = "ABCDEFGHIJKLMNOPQRST".try_into().checked()?;
        }
        let cfg = validate(draft).checked()?;
        let mut model = AcquisitionModel::demo_configured(&cfg);
        for at in [0, 1] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        let snapshot = model.snapshot();
        let mut pager = WarningPager::new();
        let mut scene = DashboardScene {
            readings: None,
            layout: Layout::new(&cfg, 1, false),
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: 1,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.,
            fps_average: 0.,
            backgrounds: [colors::RED; 8],
            overlay: None,
        };
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        let warning = Overlay::warnings(pager.select(&cfg, &snapshot, 1, 1, true).checked()?);
        let (mut led, feedback) = present_feedback(warning)?;
        for (sequence, overlay) in [
            Some(warning),
            Some(feedback),
            Some(Overlay::warnings(
                pager.select(&cfg, &snapshot, 1, 501, false).checked()?,
            )),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            scene.overlay = overlay;
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (slot, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == reference.0);
            }
            if !led.unchanged(overlay) {
                let token = FrameToken {
                    buffer: BufferId::First,
                    sequence: 10 + u64::try_from(sequence).checked()?,
                };
                check!(led.submit(token, overlay));
                check!(led.complete(token));
            }
            check_eq!(
                led.output(true),
                match overlay.and_then(Overlay::warning_phase) {
                    Some(true) => StatusLed::Red,
                    Some(false) => StatusLed::Off,
                    None => StatusLed::Green,
                }
            );
            check_eq!(led.output(false), StatusLed::Green);
        }
        check!(PopupText::new("ABCDEFGHIJKLMNOPQRSTU").is_none());
        check!(PopupText::new("bad\nmessage").is_none());
        check!(PopupText::new("\u{17c}\u{f3}\u{142}\u{107}").is_none());
        Ok(())
    }

    /// Rotation cancels the old clear completion without satisfying a newly requested Off popup's dwell.
    ///
    /// # Errors
    /// Returns an error for an old completion shutting down a rotated view.
    #[test]
    fn rotation_cancels_only_old_off_completion_even_when_new_off_is_requested() -> Result<(), String> {
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        let cfg = config(WarningMode::CycleOne, WarningScope::AllViews)?;
        let mut views = ViewSelection::new(&cfg);
        let mut bl = Backlight::new();
        let popup = bl.encoder(Page::Dashboard, 0, 2, 0).popup.checked()?;
        let first = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let clear = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        bl.frame_submitted(first);
        bl.frame_completed(first, 10);
        check!(!bl.expire_popup(popup, 2009));
        check!(bl.expire_popup(popup, 2010));
        bl.frame_submitted(clear);
        let effect = views.encoder(&cfg, &mut bl, 1, 1, 2011);
        check_eq!(effect.popup, Some(Popup::Brightness(2011, Brightness::Off)));
        bl.frame_completed(clear, 2012);
        check!(bl.compare() > 0);
        check!(
            !bl.expire_popup(effect.popup.checked()?, 9000),
            "new Off still awaits its own presented popup"
        );
        let current = FrameToken {
            buffer: BufferId::First,
            sequence: 3,
        };
        bl.frame_submitted(current);
        bl.frame_completed(current, 9001);
        check!(bl.expire_popup(effect.popup.checked()?, 11001));
        bl.frame_unchanged(11001);
        check_eq!(bl.compare(), 0);
        Ok(())
    }

    /// Both paging modes visit all 64 rules once per cycle and restart cleanly after feedback interruption.
    ///
    /// # Errors
    /// Returns an error for an unreachable warning or stale rotation after feedback.
    #[test]
    fn all64_warnings_are_reached_in_both_modes_and_feedback_restarts_cleanly() -> Result<(), String> {
        for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
            let mut draft = default_config();
            draft.views.clear();
            draft.widgets.clear();
            draft.warnings.mode = mode;
            draft.warnings.page_ms = 500;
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
                    let id = (u16::from(view) - 1) * 8 + u16::from(cell);
                    let mut w = default_widget(
                        Channel::Oil,
                        id + 1,
                        view,
                        Placement {
                            column: cell & 3,
                            row: cell >> 2_u8,
                            span: Span::OneByOne,
                        },
                    );
                    w.warning.on_ms = 1;
                    w.warning.message = format!("R{id:02}").as_str().try_into().checked()?;
                    draft.widgets.push(w).checked()?;
                }
            }
            let cfg = validate(draft).checked()?;
            let mut model = AcquisitionModel::demo_configured(&cfg);
            let values = [1., 150., 95., 80., 30., 700., 13.8, 1.];
            check!(model.ingest_batch(values, 0));
            check!(model.ingest_batch(values, 1));
            let mut pager = WarningPager::new();
            let per_page: usize = if mode == WarningMode::CycleOne { 1 } else { 3 };
            let page_count = 64_usize.div_ceil(per_page);
            let mut seen = collections::BTreeSet::new();
            for rotation in 0..page_count {
                let now = 1 + u64::try_from(rotation).checked()? * 500;
                if rotation != 0 {
                    check!(model.ingest_batch(values, now));
                }
                let page = pager.select(&cfg, &model.snapshot(), 1, now, true).checked()?;
                check_eq!(usize::from(page.number()), rotation + 1);
                check_eq!(usize::from(page.total()), page_count);
                for line in page.lines() {
                    check!(seen.insert(line.as_str().to_owned()));
                }
            }
            check_eq!(seen.len(), 64);
            let now = 1 + u64::try_from(page_count).checked()? * 500;
            check!(model.ingest_batch(values, now));
            pager.pause(now);
            check_eq!(
                pager
                    .select(&cfg, &model.snapshot(), 1, now + 1, false)
                    .checked()?
                    .lines()
                    .first()
                    .checked()?
                    .as_str(),
                "R00"
            );
            check!(pager.select(&cfg, &model.snapshot(), 1, u64::MAX, false).is_none());
        }
        Ok(())
    }

    /// Single-warning mode uses its rule palette; list mode uses the global palette even for one line.
    ///
    /// # Errors
    /// Returns an error for a palette inconsistent with the displayed rule or list.
    #[test]
    fn warning_palettes_follow_actual_rule_and_list_mode_even_for_a_single_line() -> Result<(), String> {
        use dashboard_host_validation::AlignedFrame;
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::widgets::draw_warning_page;
        for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
            let base = config(mode, WarningScope::AllViews)?;
            let mut raw = base.config().clone();
            // Only the other view's rule is enabled: never borrow current-view colour.
            for w in &mut raw.widgets {
                w.warning.enabled = w.view == 9;
            }
            raw.widgets.get_mut(4).checked()?.colors.warning = WarningColors {
                foreground: Color(0),
                background: Color(0x07FF),
            };
            raw.warning_colors = WarningColors {
                foreground: Color(0),
                background: Color(0xFFE0),
            };
            let config = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo_configured(&config);
            for at in [0, 1] {
                check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
            }
            let mut pager = WarningPager::new();
            let expected = if mode == WarningMode::CycleOne {
                config.config().widgets.get(4).checked()?.colors.warning
            } else {
                config.config().warning_colors
            };
            for (at, blink) in [(1, true), (2, false)] {
                let page = pager.select(&config, &model.snapshot(), 1, at, blink).checked()?;
                check_eq!(page.lines().len(), 1);
                check_eq!(page.lines().first().checked()?.as_str(), "OIL 4");
                check_eq!(page.colors(), expected);
                let mut frame = AlignedFrame::boxed();
                draw_warning_page(&mut St7789Renderer::new(&mut frame.0), page);
                let offset = (60 * 320 + 60) * 2;
                let background = if blink {
                    expected.background
                } else {
                    expected.foreground
                };
                check_eq!(frame.0.get(offset..offset + 2).checked()?, &background.0.to_be_bytes());
            }
            let mut old = pager.select(&config, &model.snapshot(), 1, 3, true).checked()?;
            let before = old;
            old.colors_mut().background = Color(0xF800);
            check!(old != before, "overlay retained key must include palette");
        }
        Ok(())
    }

    /// Stable priority ordering still rotates through lower-priority rules in both paging modes.
    ///
    /// # Errors
    /// Returns an error for an unstable priority order or starved lower-priority warning.
    #[test]
    fn priorities_are_stable_and_lower_priorities_rotate() -> Result<(), String> {
        for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
            let mut raw = config(mode, WarningScope::AllViews)?.config().clone();
            for (w, priority) in raw.widgets.iter_mut().zip([
                Priority::Low,
                Priority::High,
                Priority::Critical,
                Priority::High,
                Priority::Normal,
            ]) {
                w.warning.advanced.priority = priority;
            }
            let cfg = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo_configured(&cfg);
            let values = [1., 150., 95., 80., 30., 700., 13.8, 1.];
            check!(model.ingest_batch(values, 0));
            check!(model.ingest_batch(values, 1));
            let mut pager = WarningPager::new();
            let mut seen = Vec::new();
            for step in 0..if mode == WarningMode::CycleOne { 5 } else { 2 } {
                let now = 1 + step * 500;
                check_eq!(
                    model.ingest_batch(values, now),
                    step != 0,
                    "time 1 was already published"
                );
                let page = pager.select(&cfg, &model.snapshot(), 1, now, true).checked()?;
                seen.extend(page.lines().iter().map(|line| line.as_str().to_owned()));
            }
            check_eq!(seen, ["OIL 2", "OIL 1", "OIL 3", "OIL 4", "OIL 0"]);
        }
        Ok(())
    }

    /// New critical episodes around page boundaries interrupt immediately without starving persistent rules.
    ///
    /// # Errors
    /// Returns an error for an interruption that erases the scheduled page.
    #[test]
    fn repeated_new_episodes_interrupt_without_erasing_scheduled_rotation() -> Result<(), String> {
        for offset in [-1_i64, 0, 1] {
            let mut raw = config(WarningMode::CycleOne, WarningScope::AllViews)?.config().clone();
            raw.widgets.truncate(4);
            raw.warnings.page_ms = 1000;
            // Independently reactivate the first critical rule; three normal rules persist.
            raw.widgets.first_mut().checked()?.warning.trigger = 140.;
            raw.widgets.first_mut().checked()?.warning.clear = 138.;
            raw.widgets.first_mut().checked()?.warning.off_ms = 1;
            raw.widgets.first_mut().checked()?.warning.advanced.priority = Priority::Critical;
            let admitted = validate(raw).checked()?;
            let mut fixture_model = AcquisitionModel::demo_configured(&admitted);
            let mut pager = WarningPager::new();
            let sample = |model: &mut AcquisitionModel<&ValidatedConfig>, oil, now| {
                check!(model.ingest_batch([1., oil, 95., 80., 30., 700., 13.8, 1.], now));
                Ok(())
            };
            sample(&mut fixture_model, 150., 0)?;
            sample(&mut fixture_model, 150., 1)?;
            check_eq!(
                pager
                    .select(&admitted, &fixture_model.snapshot(), 1, 1, true)
                    .checked()?
                    .rules(),
                1
            );
            let mut seen = collections::BTreeSet::new();
            for cycle in 1..=4 {
                let boundary = 1_u64 + cycle * 1000;
                let event_at = boundary.checked_add_signed(offset).checked()?;
                for now in [event_at - 4, event_at - 3] {
                    sample(&mut fixture_model, 135., now)?;
                    seen.extend([pager
                        .select(&admitted, &fixture_model.snapshot(), 1, now, true)
                        .checked()?
                        .lines()
                        .first()
                        .checked()?
                        .as_str()
                        .to_owned()]);
                }
                sample(&mut fixture_model, 150., event_at - 1)?;
                seen.extend([pager
                    .select(&admitted, &fixture_model.snapshot(), 1, event_at - 1, true)
                    .checked()?
                    .lines()
                    .first()
                    .checked()?
                    .as_str()
                    .to_owned()]);
                sample(&mut fixture_model, 150., event_at)?;
                check_eq!(
                    pager
                        .select(&admitted, &fixture_model.snapshot(), 1, event_at, true)
                        .checked()?
                        .lines()
                        .first()
                        .checked()?
                        .as_str(),
                    "OIL 0"
                );
                let resumed_at = boundary.max(event_at) + 1;
                let page = pager
                    .select(&admitted, &fixture_model.snapshot(), 1, resumed_at, true)
                    .checked()?;
                seen.extend([page.lines().first().checked()?.as_str().to_owned()]);
            }
            for message in ["OIL 1", "OIL 2", "OIL 3"] {
                check!(seen.contains(message), "{offset}: {seen:?}");
            }
        }
        Ok(())
    }

    /// Maximum-length warnings invalidate both retained frames on stale, cleared and acknowledged changes.
    /// Optionally writes raw RGB565 evidence to `WARNING_EVIDENCE_DIR`; I/O failure returns an error.
    ///
    /// # Errors
    /// Returns an error for stale message status in either physical buffer.
    #[test]
    fn max_message_status_changes_invalidate_both_retained_frames() -> Result<(), String> {
        use dashboard_host_validation::configured_scene::Layout;
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::vehicle_status::VehicleStatus;
        use dashboard_host_validation::{AlignedFrame, colors};
        for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
            let mut raw = config(mode, WarningScope::AllViews)?.config().clone();
            raw.widgets.truncate(3);
            raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
            for w in &mut raw.widgets {
                w.warning.advanced.latch = true;
                w.warning.off_ms = 1;
                w.warning.message = "ABCDEFGHIJKLMNOPQRST".try_into().checked()?;
            }
            let admitted = validate(raw).checked()?;
            let mut model = AcquisitionModel::demo_configured(&admitted);
            let mut pager = WarningPager::new();
            let mut cache = DashboardCache::new();
            let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            let mut reference = AlignedFrame::boxed();
            let mut previous = None;
            for stage in 0_u8..4 {
                let now = 1 + u64::from(stage) * 10;
                publish_warning(&mut model, stage, now)?;
                let snapshot = model.snapshot();
                let page = pager.select(&admitted, &snapshot, 1, now, true).checked()?;
                check_eq!(
                    page.status(0),
                    [
                        "LATCHED",
                        "LATCHED / DATA STALE",
                        "CLEARED / ACK",
                        "ACTIVE / ACKNOWLEDGED"
                    ]
                    .get(usize::from(stage))
                    .copied()
                    .checked()?
                );
                if let Some(last) = previous {
                    check!(page != last);
                }
                previous = Some(page);
                let scene = DashboardScene {
                    readings: None,
                    layout: Layout::new(&admitted, 1, false),
                    measurements: &snapshot,
                    status: VehicleStatus::Demo,
                    now_ms: now,
                    blink_on: true,
                    boost_psi: false,
                    fps_mode: FpsMode::Off,
                    fps_instant: 0.,
                    fps_average: 0.,
                    backgrounds: [colors::BLACK; 8],
                    overlay: Some(Overlay::warnings(page)),
                };
                scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
                for (slot, frame) in frames.iter_mut().enumerate() {
                    let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene);
                    redraw::check(redraw, &scene);
                    check!(frame.0 == reference.0, "{mode:?} stage{stage} slot{slot}");
                }
                if let Some(dir) = env::var_os("WARNING_EVIDENCE_DIR") {
                    fs::write(
                        path::Path::new(&dir).join(format!("{mode:?}-{stage}.rgb565")),
                        &reference.0[..],
                    )
                    .checked()?;
                }
            }
        }
        Ok(())
    }

    /// Repeated interruptions and a long stall retain bounded rotation; a replacement acquisition run resets it.
    ///
    /// # Errors
    /// Returns an error for unbounded page advancement or a missed run reset.
    #[test]
    fn interruption_churn_and_long_stall_keep_bounded_rotation_and_run_reset() -> Result<(), String> {
        let mut raw = config(WarningMode::CycleOne, WarningScope::AllViews)?.config().clone();
        raw.widgets.truncate(4);
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        for w in &mut raw.widgets {
            w.warning.advanced.latch = true;
            w.warning.off_ms = 1;
        }
        raw.widgets.first_mut().checked()?.warning.trigger = 140.;
        raw.widgets.first_mut().checked()?.warning.clear = 138.;
        raw.widgets.first_mut().checked()?.warning.advanced.priority = Priority::Critical;
        raw.widgets.get_mut(1).checked()?.warning.trigger = 145.;
        raw.widgets.get_mut(1).checked()?.warning.clear = 143.;
        raw.widgets.get_mut(1).checked()?.warning.advanced.priority = Priority::High;
        let admitted = validate(raw).checked()?;
        let mut fixture_model = AcquisitionModel::demo_configured(&admitted);
        let mut rotation = WarningPager::new();
        let sample = |model: &mut AcquisitionModel<&ValidatedConfig>, value, now| {
            check!(model.ingest_batch([1., value, 95., 80., 30., 700., 13.8, 1.], now));
            Ok(())
        };
        sample(&mut fixture_model, 150., 0)?;
        sample(&mut fixture_model, 150., 1)?;
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 1, true)
                .checked()?
                .rules(),
            1
        );
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 501, true)
                .checked()?
                .rules(),
            2
        );
        sample(&mut fixture_model, 135., 550)?;
        sample(&mut fixture_model, 135., 551)?;
        sample(&mut fixture_model, 142., 600)?;
        sample(&mut fixture_model, 142., 601)?;
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 601, true)
                .checked()?
                .rules(),
            1
        );
        sample(&mut fixture_model, 150., 650)?;
        sample(&mut fixture_model, 150., 651)?;
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 651, true)
                .checked()?
                .rules(),
            1
        );
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 1001, true)
                .checked()?
                .rules(),
            4
        );
        fixture_model.tick(4501);
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 4501, true)
                .checked()?
                .rules(),
            2
        );
        let mut replacement = AcquisitionModel::demo_configured(&admitted);
        sample(&mut replacement, 150., 4501)?;
        sample(&mut replacement, 150., 4502)?;
        check_eq!(
            rotation
                .select(&admitted, &replacement.snapshot(), 1, 4502, true)
                .checked()?
                .rules(),
            1
        );
        Ok(())
    }

    /// A new warning outside the current view interrupts snooze without displaying that out-of-scope rule.
    ///
    /// # Errors
    /// Returns an error for a snooze or visibility change inconsistent with the current scope.
    #[test]
    fn out_of_view_event_interrupts_snooze_without_overriding_current_view_scope() -> Result<(), String> {
        use dashboard_host_validation::warning_state::WarningCommand;
        let mut raw = config(WarningMode::CycleOne, WarningScope::CurrentView)?
            .config()
            .clone();
        let other = raw.widgets.get(4).checked()?.clone();
        raw.widgets.truncate(1);
        raw.widgets.push(other).checked()?;
        raw.widgets.get_mut(1).checked()?.warning.trigger = 140.;
        raw.widgets.get_mut(1).checked()?.warning.clear = 138.;
        raw.widgets.get_mut(1).checked()?.warning.advanced.priority = Priority::Critical;
        raw.widgets.first_mut().checked()?.warning.advanced.snooze_s = 5;
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let admitted = validate(raw).checked()?;
        let mut fixture_model = AcquisitionModel::demo_configured(&admitted);
        let mut rotation = WarningPager::new();
        for at in [0, 1] {
            check!(fixture_model.ingest_batch([1., 135., 95., 80., 30., 700., 13.8, 1.], at));
        }
        check_eq!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 1, true)
                .checked()?
                .rules(),
            1
        );
        let before = fixture_model.snapshot();
        check_eq!(
            fixture_model
                .apply_warning_command(
                    WarningCommand {
                        request_id: 1,
                        run_id: before.warning_run_id().checked()?,
                        observed_event_serial: before.warning_event_serial(),
                        rules: 1,
                    },
                    2,
                )
                .accepted,
            1
        );
        check!(
            rotation
                .select(&admitted, &fixture_model.snapshot(), 1, 2, true)
                .is_none()
        );
        for at in [100, 101] {
            check!(fixture_model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        let page = rotation
            .select(&admitted, &fixture_model.snapshot(), 1, 101, true)
            .checked()?;
        check_eq!(page.rules(), 1);
        check_eq!(page.lines().first().checked()?.as_str(), "OIL 0");
        Ok(())
    }

    /// A stale row index must have no status text, including outside fixed storage.
    ///
    /// # Errors
    /// Returns an error if an unavailable row yields status text.
    #[test]
    fn stale_warning_row_never_exposes_unrelated_status() -> Result<(), String> {
        use dashboard_host_validation::view_state::WarningPage;
        let page = WarningPage::palette_sample(WarningColors::default(), false);
        for row in [1_usize, 2, 3, usize::MAX] {
            check_eq!(page.status(row), "", "unavailable row {row}");
        }
        Ok(())
    }

    use dashboard_host_validation::status_led::PresentedLed;
    /// Present `warning` and return the LED owner with the completed replacement view overlay.
    ///
    /// # Errors
    /// Returns a stale frame acceptance, missing text or incorrect LED transition.
    fn present_feedback(warning: Overlay) -> Result<(PresentedLed, Overlay), String> {
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::status_led::StatusLed;
        use dashboard_host_validation::view_state::PopupText;
        let mut led = PresentedLed::new();
        let first = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let wrong = FrameToken {
            buffer: BufferId::Second,
            sequence: 1,
        };

        check!(led.submit(first, Some(warning)));
        check_eq!(led.output(true), StatusLed::Green);
        check!(!led.complete(wrong));
        check!(led.complete(first));
        check_eq!(led.output(true), StatusLed::Red);
        let feedback = Overlay::View(PopupText::new("Second").checked()?);
        let second = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        check!(led.submit(second, Some(feedback)));
        check!(!led.complete(first));
        check_eq!(
            led.output(true),
            StatusLed::Red,
            "queued view must not change panel indicator early"
        );
        check!(led.complete(second));
        check_eq!(led.output(true), StatusLed::Green);

        Ok((led, feedback))
    }
    /// Apply `stage` of the maximum-message warning lifecycle to `model` at `now` ms.
    ///
    /// # Errors
    /// Returns a sample, fault or acknowledgment admission failure.
    fn publish_warning(
        model: &mut AcquisitionModel<&ValidatedConfig>,
        stage: u8,
        now: u64,
    ) -> Result<(), String> {
        use dashboard_host_validation::samples::{Quality, SensorId};
        use dashboard_host_validation::warning_state::WarningCommand;
        match stage {
            0 => {
                for at in [0, 1] {
                    check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
                }
            }
            1 => {
                check!(model.mark_fault(SensorId::Oil, Quality::TransportError, now));
            }
            2 => {
                for at in [now.checked_sub(1).checked()?, now] {
                    check!(model.ingest_batch([1., 90., 95., 80., 30., 700., 13.8, 1.], at));
                }
            }
            _ => {
                for at in [now.checked_sub(1).checked()?, now] {
                    check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
                }
                let snap = model.snapshot();
                check_eq!(
                    model
                        .apply_warning_command(
                            WarningCommand {
                                request_id: 1,
                                run_id: snap.warning_run_id().checked()?,
                                observed_event_serial: snap.warning_event_serial(),
                                rules: 7,
                            },
                            now,
                        )
                        .accepted,
                    7
                );
            }
        }

        Ok(())
    }
}
