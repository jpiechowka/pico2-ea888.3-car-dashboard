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
//! Callback retirement regressions using synthetic handles and shared rendered pixels.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Callback retirement regressions using synthetic handles and shared rendered pixels.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::Editor;
    use dashboard_configurator::frame_callbacks::FrameCallbacks;
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_core::input_model::EncoderBatch;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Assert final physical release cancels old RAF ownership and allows candidate repaint
    /// without publishing candidate state as accepted simulator completion.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn final_held_release_retires_pending_inspection_draw_and_allows_new_pixels() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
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
        let accepted = (sim.source_key(), sim.snapshot(), sim.now_ms(), sim.session().page());
        let mut preview = Preview::new();
        let before = preview.render_candidate_simulation(&sim, &proof).checked()?.to_vec();
        let mut callbacks = FrameCallbacks::new();
        let old_callback = callbacks
            .gate()
            .capture_for_editor(sim.source_key(), editor.accepted_config_key())
            .checked()?;

        // Adapter ordering: continuously held Debug A, then last release + debounce tick.
        let mut held = [false; 4];
        *held.get_mut(ButtonId::AGp12.index()).checked()? = true;
        let start = sim.display_now_ms();
        sim.physical_at(held, EncoderBatch::default(), start + 1);
        sim.physical_at(held, EncoderBatch::default(), start + 51);
        sim.physical_at(held, EncoderBatch::default(), start + 1551);
        sim.physical_at([false; 4], EncoderBatch::default(), start + 1552);
        sim.physical_at([false; 4], EncoderBatch::default(), start + 1602);
        let old_draw = callbacks.queue_appearance().checked()?;
        callbacks.set_appearance_handle(old_draw, 11_i32).checked()?;
        *callbacks.completion_mut() = Some(12_i32);
        let mut cancelled = Vec::new();
        callbacks.retire(|retired_handle| cancelled.push(retired_handle)); // final release interval cleanup
        check!(
            !callbacks
                .gate()
                .is_current_for_editor(old_callback, sim.source_key(), editor.accepted_config_key())
        );

        sim.rotate(-1); // next candidate update must schedule and actually repaint
        let new_draw = callbacks
            .queue_appearance()
            .checked()
            .map_err(|error| format!("interval retirement must free the inspection draw slot: {error}"))?;
        callbacks.set_appearance_handle(new_draw, 13_i32).checked()?;
        check!(
            !callbacks.finish_appearance(old_draw),
            "late retired RAF cannot clear a newer draw"
        );
        check!(callbacks.queue_appearance().is_none(), "new draw still owns the slot");
        check!(callbacks.finish_appearance(new_draw));
        let after = preview.render_candidate_simulation(&sim, &proof).checked()?;
        check!(
            after != before,
            "the new admitted callback paints candidate brightness pixels"
        );
        check_eq!(cancelled, [12_i32, 11_i32]);
        check_eq!(
            (sim.source_key(), sim.snapshot(), sim.now_ms(), sim.session().page()),
            accepted
        );
        check_eq!(sim.completed_frame(), None);
        Ok(())
    }

    #[test]
    /// Assert stale callbacks and scheduling failures cannot release a newer reservation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn late_finished_draw_and_scheduler_failure_cannot_clear_a_new_request() -> Result<(), String> {
        let mut callbacks = FrameCallbacks::new();
        let first = callbacks.queue_appearance().checked()?;
        check!(callbacks.finish_appearance(first)); // scheduling failed
        let second = callbacks.queue_appearance().checked()?;
        callbacks.set_appearance_handle(second, 22_i32).checked()?;
        check!(!callbacks.finish_appearance(first));
        check_eq!(callbacks.set_appearance_handle(first, 21_i32), Err(21_i32));
        check!(callbacks.queue_appearance().is_none());
        let mut cancelled = Vec::new();
        callbacks.retire(|handle| cancelled.push(handle));
        check_eq!(cancelled, [22_i32]);
        check!(!callbacks.finish_appearance(second));
        check!(callbacks.queue_appearance().is_some());
        callbacks.retire(|handle| cancelled.push(handle)); // slot queued before a handle is installed
        check_eq!(cancelled, [22_i32]);
        check!(callbacks.queue_appearance().is_some());

        Ok(())
    }
}
