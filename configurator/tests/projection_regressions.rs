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
//! Independent shared-render composition checks for accepted and inspection projections.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Independent shared-render composition checks for accepted and inspection projections.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::Editor;
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_core::backlight::Brightness;
    use dashboard_core::colors::BLACK;
    use dashboard_core::dashboard::Overlay;
    use dashboard_core::debug_view::{DebugData, DebugPage};
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    use dashboard_core::display::{FrameBuffer, St7789Renderer};
    use embedded_graphics::prelude::DrawTarget as _;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns independently composed Debug framebuffer for `sim`, using display inspection
    /// session when `inspection` and candidate config when `candidate`.
    ///
    /// The candidate requires a live inspection proof; absent proof or impossible drawing failure returns an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn debug_pixels(
        sim: &ControlSimulator,
        inspection: bool,
        candidate: bool,
    ) -> Result<Box<FrameBuffer>, String> {
        let session = if inspection {
            sim.display_session()
        } else {
            sim.session()
        };
        let config = if candidate {
            sim.inspection_candidate().checked()?.config()
        } else {
            sim.config()
        };
        let data = DebugData {
            source_status: Some("SYNTHETIC DEMO"),
            config_fault: Some(inspection && !candidate),
            brightness: Some(session.backlight().brightness()),
            settings_status: Some(if candidate {
                "UNAPPLIED JSON"
            } else if inspection {
                "INSPECTION ONLY"
            } else {
                "ACCEPTED CONFIG"
            }),
            ..Default::default()
        };
        let mut pixels = Box::new(FrameBuffer::new());
        let mut display = St7789Renderer::new(&mut pixels);
        DebugPage::new(&data, &config.config().controls).draw(&mut display);
        if let Some(overlay) = Overlay::configured_for_page(ControlPage::Debug, session.overlay(config), None) {
            overlay.draw(&mut display);
        }
        if session.backlight().compare() == 0 {
            display.clear(BLACK).checked()?;
        }
        Ok(pixels)
    }

    #[test]
    /// Debug output matches independent shared rendering through brightness feedback, expiry, off and restore.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn accepted_debug_composes_rotation_toggle_and_expired_feedback() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Debug);
        let mut preview = Preview::new();
        for step in 0_i32..5_i32 {
            match step {
                0_i32 => sim.rotate(-1),
                1_i32 | 3_i32 => sim.advance(2100),
                2_i32 | 4_i32 => sim.click(),
                _ => return Err("unexpected fixture variant".to_owned()),
            }
            if matches!(step, 0_i32 | 2_i32 | 4_i32) {
                check!(matches!(
                    sim.session().overlay(sim.config()),
                    Some(Overlay::Brightness(Brightness::Percent(_)))
                ));
            } else {
                check_eq!(sim.session().overlay(sim.config()), None);
            }
            check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            check!(
                preview.rgb565() == &debug_pixels(&sim, false, false)?[..],
                "Debug composition step {step}"
            );
            if step == 3_i32 {
                check_eq!(sim.session().backlight().compare(), 0);
                check!(preview.rgb565().iter().all(|byte| *byte == 0));
            }
        }

        Ok(())
    }

    #[test]
    /// Candidate/invalid Debug controls alter only inspection pixels, preserving accepted pending bytes,
    /// clock/source/completion/LED metadata and denying physical-frame acknowledgment.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn inspection_debug_overlay_preserves_accepted_pending_bytes_and_metadata() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        sim.require_frame_completion();
        sim.tap(ButtonId::YGp15);
        sim.rotate(-1);
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 71,
        };
        let mut timing = Preview::new();
        let pending = timing.render_simulation_submitted(&mut sim, token).checked()?.to_vec();
        check!(timing.rgb565() == &debug_pixels(&sim, false, false)?[..]);
        let accepted = (
            sim.source_key(),
            sim.snapshot(),
            sim.now_ms(),
            sim.completed_frame(),
            sim.completed_warning(),
            sim.led_duty(),
            sim.session().popup(),
            sim.session().backlight().compare(),
        );
        let handle = editor.open_json().checked()?;
        let mut raw = editor.preview().config().clone();
        raw.views.first_mut().checked()?.name = "CANDIDATE".try_into().checked()?;
        let parse = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(parse).checked()?;
        let proof = editor.json_draft().checked()?.preview_proof().checked()?;
        let mut scratch = Preview::new();
        for candidate in [true, false] {
            if candidate {
                sim.inspect_candidate(proof.clone());
            } else {
                sim.inspect_invalid(raw.controls);
            }
            sim.tap(ButtonId::YGp15);
            check_eq!(sim.display_session().page(), ControlPage::Debug);
            for step in 0_i32..4_i32 {
                match step {
                    0_i32 => sim.rotate(-1),
                    1_i32 | 3_i32 => sim.advance(2100),
                    2_i32 => sim.click(),
                    _ => return Err("unexpected fixture variant".to_owned()),
                }
                if candidate {
                    check_eq!(
                        scratch.render_candidate_simulation(&sim, &proof).map(<[u8]>::len),
                        Ok(320 * 240 * 4)
                    );
                } else {
                    check_eq!(
                        scratch.render_inspection(&sim, None).map(<[u8]>::len),
                        Ok(320 * 240 * 4)
                    );
                }
                check!(
                    scratch.rgb565() == &debug_pixels(&sim, true, candidate)?[..],
                    "inspection {candidate}, step {step}"
                );
                if step == 3_i32 {
                    check_eq!(sim.display_session().backlight().compare(), 0);
                    check!(scratch.rgb565().iter().all(|byte| *byte == 0));
                }
                check_eq!(timing.pending_pixels(&sim, token), Some(pending.as_slice()));
                check_eq!(
                    (
                        sim.source_key(),
                        sim.snapshot(),
                        sim.now_ms(),
                        sim.completed_frame(),
                        sim.completed_warning(),
                        sim.led_duty(),
                        sim.session().popup(),
                        sim.session().backlight().compare()
                    ),
                    accepted
                );
                check!(!sim.complete_frame(token));
            }
        }
        Ok(())
    }

    #[test]
    /// Candidate Logs history remains separate; invalid JSON and Discard restore accepted pixels and scroll anchor.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn accepted_logs_keep_history_anchor_during_invalid_json_and_discard() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        sim.tap(ButtonId::YGp15);
        sim.tap(ButtonId::YGp15);
        sim.rotate(-8);
        let accepted_anchor = sim.session().log_anchor();
        check!(accepted_anchor.is_some());
        let accepted_page = sim.log_page();
        let mut expected = Box::new(FrameBuffer::new());
        let mut display = St7789Renderer::new(&mut expected);
        accepted_page.draw_full(&mut display);
        accepted_page.draw_hint(&mut display, &editor.preview().config().controls);
        let mut preview = Preview::new();
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(preview.rgb565() == &expected[..]);

        let handle = editor.open_json().checked()?;
        let mut raw = editor.preview().config().clone();
        raw.views.first_mut().checked()?.name = "CANDIDATE".try_into().checked()?;
        let parse = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(parse).checked()?;
        let proof = editor.json_draft().checked()?.preview_proof().checked()?;
        sim.inspect_candidate(proof.clone());
        sim.tap(ButtonId::YGp15);
        sim.tap(ButtonId::YGp15);
        sim.rotate(-2);
        check!(sim.display_session().log_anchor() != accepted_anchor);
        let candidate_page = sim.log_page();
        let mut candidate_expected = Box::new(FrameBuffer::new());
        let mut candidate_display = St7789Renderer::new(&mut candidate_expected);
        candidate_page.draw_full(&mut candidate_display);
        candidate_page.draw_hint(&mut candidate_display, &raw.controls);
        check_eq!(
            preview.render_candidate_simulation(&sim, &proof).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgb565() == &candidate_expected[..]);
        check!(candidate_expected[..] != expected[..]);

        let invalid_parse = editor.set_json_text(handle, "{".into()).checked()?;
        editor.finish_json_parse(invalid_parse).checked()?;
        sim.inspect_invalid(editor.preview().config().controls);
        check_eq!(sim.display_session().log_anchor(), None);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() == &expected[..],
            "invalid JSON must display accepted HISTORY"
        );
        editor.discard_json().checked()?;
        sim.resume_accepted_bindings();
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(sim.session().log_anchor(), accepted_anchor);
        check!(
            preview.rgb565() == &expected[..],
            "Discard must preserve accepted HISTORY"
        );
        Ok(())
    }
}
