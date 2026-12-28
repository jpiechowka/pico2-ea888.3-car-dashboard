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
//! Brightness controls tied to completed feedback and clear-frame presentation.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Drive physical clicks through feedback, completion and cancellation.
    use dashboard_host_validation::backlight::{Backlight, Brightness};
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::pages::Page;
    use dashboard_host_validation::popup::Popup;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::settings::Settings;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a buffer-A fixture token with caller-selected `sequence` identity.
    fn frame(sequence: u64) -> FrameToken {
        FrameToken {
            buffer: BufferId::First,
            sequence,
        }
    }

    /// Recovery from every shutdown phase restores Full and invalidates late popup/clear completions.
    ///
    /// # Errors
    /// Returns an error on a stale off receipt or failure to recover full duty.
    #[test]
    fn recovery_wakes_every_off_phase_and_invalidates_old_completion() -> Result<(), String> {
        for phase in 0_i32..5_i32 {
            let mut bl = Backlight::new();
            let off = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
            if phase >= 1_i32 {
                bl.frame_submitted(frame(1));
            }
            if phase >= 2_i32 {
                bl.frame_completed(frame(1), 100);
                check!(bl.expire_popup(off, 2100));
            }
            if phase >= 3_i32 {
                bl.frame_submitted(frame(2));
            }
            if phase >= 4_i32 {
                bl.frame_completed(frame(2), 2150);
            }
            bl.wake_full();
            bl.frame_completed(frame(1), 2200);
            bl.frame_completed(frame(2), 2200);
            bl.frame_unchanged(2200);
            check_eq!(bl.brightness(), Brightness::Full);
            check_eq!(bl.compare(), 10000);
            let recovered_popup = bl.encoder(Page::Debug, 0, 1, 2300).popup.checked()?;
            check!(bl.expire_popup(recovered_popup, 4000));
            check!(bl.encoder(Page::Debug, 0, 1, 4100).press_applied);
            check_eq!(
                bl.brightness(),
                Brightness::Full,
                "recovery also resets restore brightness"
            );
        }
        Ok(())
    }

    /// The two-second Off dwell starts at first popup completion, unaffected by render delay or later frames.
    ///
    /// # Errors
    /// Returns an error on a countdown started without a completed feedback frame.
    #[test]
    fn off_countdown_starts_on_first_popup_completion_despite_render_delay() -> Result<(), String> {
        let mut bl = Backlight::new();
        let popup = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
        check!(!bl.expire_popup(popup, 4000), "unpresented popup must not expire");
        check_eq!(bl.compare(), 5000);
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 4500);
        bl.frame_submitted(frame(2));
        bl.frame_completed(frame(2), 4600);
        check!(!bl.expire_popup(popup, 6499));
        check!(
            bl.expire_popup(popup, 6500),
            "later popup frames must not restart countdown"
        );
        bl.frame_completed(frame(2), 6501);
        check_eq!(bl.compare(), 5000);
        bl.frame_submitted(frame(3));
        bl.frame_completed(frame(3), 6530);
        check_eq!(bl.compare(), 0);
        Ok(())
    }

    /// Repeated identical Off feedback gets a fresh dwell from unchanged-frame acknowledgment.
    ///
    /// # Errors
    /// Returns an error on reuse of elapsed time from a previous shutdown popup.
    #[test]
    fn identical_off_popup_starts_a_fresh_dwell_without_a_new_transfer() -> Result<(), String> {
        let mut bl = Backlight::new();
        check!(bl.encoder(Page::Dashboard, 0, 2, 100).press_applied);
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 100);
        // Three clicks while the same OFF popup is already on the panel. The
        // final framebuffer is identical, so the renderer can legitimately idle.
        let again = bl.encoder(Page::Dashboard, 0, 3, 1000).popup.checked()?;
        bl.frame_unchanged(1000);
        check!(!bl.expire_popup(again, 2999));
        check!(bl.expire_popup(again, 3000));
        bl.frame_submitted(frame(2));
        bl.frame_completed(frame(2), 3010);
        check_eq!(bl.compare(), 0);
        Ok(())
    }

    /// Every saved brightness boots Full while preserving units and FPS preferences.
    ///
    /// # Errors
    /// Returns an error on a dim boot or loss of the stored restore level.
    #[test]
    fn legacy_off_or_dim_settings_boot_full_and_keep_other_preferences() -> Result<(), String> {
        for previous in 0..=100 {
            let saved = Settings::new(previous, 37, true, FpsMode::Combined).checked()?;
            let boot = saved.for_boot();
            check_eq!(boot.brightness(), 100);
            check_eq!(boot.restore_brightness(), 100);
            check!(boot.boost_psi());
            check_eq!(boot.fps(), FpsMode::Combined);
        }
        Ok(())
    }

    /// Dashboard clicks cycle exact Full/Dim/Off duties; shutdown requires the matching clear-frame lease.
    ///
    /// # Errors
    /// Returns an error on a PWM step or feedback sequence outside the click cycle.
    #[test]
    fn dashboard_click_cycles_exact_pwm_levels_and_ignores_rotation() -> Result<(), String> {
        let mut bl = Backlight::new();
        check_eq!(bl.compare(), 10_000);
        check!(bl.encoder(Page::Dashboard, -128, 0, 0).popup.is_none());
        check_eq!(bl.compare(), 10_000);
        let dim = bl.encoder(Page::Dashboard, 0, 1, 100);
        check!(dim.press_applied);
        check!(matches!(dim.popup, Some(Popup::Brightness(100, Brightness::Dim))));
        check_eq!(bl.compare(), 5_000);
        let off = bl.encoder(Page::Dashboard, 0, 1, 200).popup.checked()?;
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 200);
        check_eq!(bl.compare(), 5_000, "OFF feedback must remain lit");
        check!(!off.is_expired_at(2199));
        check!(off.is_expired_at(2200));
        check!(!bl.expire_popup(off, 2199));
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 2300);
        check_eq!(bl.compare(), 5_000, "early expiry must not arm shutdown");
        check!(bl.expire_popup(off, 2200));
        bl.frame_completed(frame(1), 2300);
        check_eq!(bl.compare(), 5_000, "old popup frame completion must not switch off");
        bl.frame_submitted(frame(2));
        bl.frame_completed(
            FrameToken {
                buffer: BufferId::Second,
                sequence: 2,
            },
            2300,
        );
        check_eq!(bl.compare(), 5_000, "wrong lease must not switch off");
        bl.frame_completed(frame(2), 2300);
        check_eq!(bl.compare(), 0);
        check!(bl.encoder(Page::Dashboard, 0, 1, 2300).press_applied);
        check_eq!(bl.compare(), 10_000);
        bl.frame_completed(frame(2), 2300);
        check_eq!(bl.compare(), 10_000, "late completion cannot switch off again");
        Ok(())
    }

    /// Coalesced clicks retain every modulo-three transition, keeping Off feedback lit at half duty.
    ///
    /// # Panics
    /// Fails if a coalesced press is lost or applied twice.
    #[test]
    fn every_coalesced_dashboard_press_is_counted_modulo_three() {
        for (presses, wanted, duty) in [
            (1, Brightness::Dim, 5000),
            (2, Brightness::Off, 5000),
            (3, Brightness::Full, 10000),
            (4, Brightness::Dim, 5000),
            (5, Brightness::Off, 5000),
            (6, Brightness::Full, 10000),
            (7, Brightness::Dim, 5000),
            (8, Brightness::Off, 5000),
        ] {
            let mut bl = Backlight::new();
            let event = bl.encoder(Page::Dashboard, 0, presses, 50);
            assert!(event.press_applied);
            assert_eq!(bl.brightness(), wanted, "{presses} clicks");
            assert_eq!(bl.compare(), duty, "{presses} clicks");
        }
    }

    /// A subsequent click cancels shutdown before or after clear submission despite late acknowledgments.
    ///
    /// # Errors
    /// Returns an error on an off transition that survives an explicit cancellation.
    #[test]
    fn dashboard_shutdown_can_be_cancelled_before_or_after_clear_submission() -> Result<(), String> {
        for submitted in [false, true] {
            let mut bl = Backlight::new();
            let off = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
            bl.frame_submitted(frame(1));
            bl.frame_completed(frame(1), 100);
            if submitted {
                check!(bl.expire_popup(off, 2100));
                bl.frame_submitted(frame(1));
            }
            check!(bl.encoder(Page::Dashboard, 0, 1, 2200).press_applied);
            check!(bl.expire_popup(off, 2300));
            bl.frame_completed(frame(1), 2300);
            bl.frame_unchanged(2300);
            check_eq!(bl.compare(), 10_000);
        }
        Ok(())
    }

    /// Replaced feedback or navigation resolves pending Dashboard Off to Dim without blackout.
    ///
    /// # Errors
    /// Returns an error on a pending shutdown after navigation or replacement feedback.
    #[test]
    fn page_change_or_replacement_cancels_dashboard_off_without_blackout() -> Result<(), String> {
        for clearing in [false, true] {
            let mut bl = Backlight::new();
            let off = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
            bl.frame_submitted(frame(1));
            bl.frame_completed(frame(1), 100);
            if clearing {
                check!(bl.expire_popup(off, 2100));
                bl.frame_submitted(frame(5));
            }
            bl.interrupt_feedback();
            check!(bl.expire_popup(off, 2200));
            bl.frame_completed(frame(5), 2300);
            check_eq!(bl.compare(), 5000);
            check_eq!(bl.brightness(), Brightness::Dim);
        }
        Ok(())
    }

    /// An unchanged cleared presentation can finish shutdown only after popup expiry has armed it.
    ///
    /// # Errors
    /// Returns an error on a cleared frame that cannot complete the armed transition.
    #[test]
    fn unchanged_cleared_frame_can_finish_shutdown_without_dma() -> Result<(), String> {
        let mut bl = Backlight::new();
        let off = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 100);
        bl.frame_unchanged(2300);
        check_eq!(bl.compare(), 5000);
        check!(bl.expire_popup(off, 2100));
        bl.frame_unchanged(2300);
        check_eq!(bl.compare(), 0);
        Ok(())
    }

    /// Debug retains nonlinear percent PWM, 1.5-second toggle feedback and bounded extreme rotation.
    ///
    /// # Errors
    /// Returns an error on a changed Debug route or brightness step.
    #[test]
    fn debug_keeps_legacy_rotation_toggle_and_short_popup() -> Result<(), String> {
        let mut bl = Backlight::new();
        let event = bl.encoder(Page::Debug, -1, 0, 100);
        check!(event.motion_applied);
        check_eq!(bl.compare(), 9725);
        check!(matches!(
            event.popup,
            Some(Popup::Brightness(_, Brightness::Percent(95)))
        ));
        let off = bl.encoder(Page::Debug, 0, 1, 200).popup.checked()?;
        check!(!off.is_expired_at(1699));
        check!(bl.expire_popup(off, 1700));
        check_eq!(bl.compare(), 0);
        check!(bl.encoder(Page::Debug, 0, 1, 1800).press_applied);
        check_eq!(bl.compare(), 9725);
        check!(bl.encoder(Page::Debug, 0, 2, 1900).popup.is_none());
        check_eq!(bl.compare(), 9725);
        check!(bl.encoder(Page::Debug, i32::MIN, 0, 2000).motion_applied);
        check_eq!(bl.compare(), 0);
        check!(bl.encoder(Page::Debug, i32::MAX, 0, 2100).motion_applied);
        check_eq!(bl.compare(), 10_000);
        Ok(())
    }

    /// Logs ignore brightness controls; interrupted Debug toggles preserve the exact restore duty.
    ///
    /// # Panics
    /// Fails if the Logs mapping changes duty or breaks Debug navigation.
    #[test]
    fn logs_encoder_never_changes_backlight_and_debug_interruption_preserves_toggle() {
        let mut bl = Backlight::new();
        assert!(bl.encoder(Page::Dashboard, 0, 1, 0).press_applied);
        let event = bl.encoder(Page::Logs, 128, 8, 100);
        assert!(event.popup.is_none());
        assert!(!event.press_applied && !event.motion_applied);
        assert_eq!(bl.compare(), 5000);
        assert!(bl.encoder(Page::Debug, 0, 1, 200).press_applied);
        bl.interrupt_feedback();
        assert_eq!(bl.compare(), 0);
        assert!(bl.encoder(Page::Debug, 0, 1, 300).press_applied);
        assert_eq!(bl.compare(), 5000, "Debug restores exact preset, without rounding duty");
    }

    /// Reversed popup time cancels pending Off safely; a dwell ending at `u64::MAX` still expires.
    ///
    /// # Errors
    /// Returns an error on an unsafe shutdown after time reversal or a missed deadline.
    #[test]
    fn regressed_popup_clock_keeps_light_on_and_deadline_handles_u64_end() -> Result<(), String> {
        let mut bl = Backlight::new();
        let off = bl.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), 100);
        check!(bl.expire_popup(off, 99));
        bl.frame_unchanged(2300);
        check_eq!(bl.compare(), 5000);
        check_eq!(bl.brightness(), Brightness::Dim);
        let last_popup = bl.encoder(Page::Dashboard, 0, 1, u64::MAX - 2000).popup.checked()?;
        bl.frame_submitted(frame(1));
        bl.frame_completed(frame(1), u64::MAX - 2000);
        check!(!last_popup.is_expired_at(u64::MAX - 1));
        check!(bl.expire_popup(last_popup, u64::MAX));
        bl.frame_unchanged(2300);
        check_eq!(bl.compare(), 0);
        Ok(())
    }
}
