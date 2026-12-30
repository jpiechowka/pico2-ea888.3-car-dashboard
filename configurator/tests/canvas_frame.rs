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
//! Pixel-publication authority across scene, draft, geometry and editor identity changes.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Pixel-publication authority across scene, draft, geometry and editor identity changes.
    use dashboard_configurator::canvas_frame::{CanvasFrame, PreviewMode, PublishedCanvas};
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns `owner`'s selected view identity in `mode`; returns an error if the fixture loses its view.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn frame(
        owner: &Editor,
        mode: PreviewMode,
    ) -> Result<CanvasFrame, String> {
        Ok(CanvasFrame::capture(
            owner,
            mode,
            owner
                .editing_config()
                .view_orientation(owner.selection().view)
                .checked()?
                .geometry(),
        ))
    }
    /// Return a valid two-view editor; return an error on fixture capacity or validation drift.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn editor() -> Result<Editor, String> {
        let mut config = default_config();
        config
            .views
            .push(View {
                id: 2,
                name: "Second".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        Editor::new(config).checked()
    }

    #[test]
    /// Assert switching lanes grants no pointer authority until appearance pixels succeed.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn current_mode_cannot_admit_retained_simulation_or_startup_pixels() -> Result<(), String> {
        for mode in [PreviewMode::Simulation, PreviewMode::Startup] {
            let owner = editor()?;
            let mut canvas = PublishedCanvas::default();
            check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
            canvas.publish(frame(&owner, mode)?, Ok::<(), ()>(())).checked()?;
            check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
            check!(
                canvas
                    .publish(frame(&owner, PreviewMode::Appearance)?, Err("canvas failure"))
                    .is_err()
            );
            check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
            canvas
                .publish(frame(&owner, PreviewMode::Appearance)?, Ok::<(), ()>(()))
                .checked()?;
            check!(canvas.permits(frame(&owner, PreviewMode::Appearance)?));
        }

        Ok(())
    }

    #[test]
    /// Assert view/revision changes and failed writes revoke old pixel authority.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn same_shape_view_and_revision_changes_wait_for_successful_publication() -> Result<(), String> {
        let mut owner = editor()?;
        let mut canvas = PublishedCanvas::default();
        canvas
            .publish(frame(&owner, PreviewMode::Appearance)?, Ok::<(), ()>(()))
            .checked()?;
        check_eq!(owner.select(Selection { view: 2, widget: None }), Ok(owner.revision()));
        let requested = frame(&owner, PreviewMode::Appearance)?;
        check!(!canvas.permits(requested));
        check!(canvas.publish(requested, Err("putImageData")).is_err());
        check!(!canvas.permits(requested));
        canvas.publish(requested, Ok::<(), ()>(())).checked()?;
        check!(canvas.permits(requested));
        check_eq!(owner.apply(Edit::SetReducedMotion(true)), Ok(owner.revision()));
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
        canvas
            .publish(frame(&owner, PreviewMode::Appearance)?, Ok::<(), ()>(()))
            .checked()?;
        canvas.fail();
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));

        Ok(())
    }

    #[test]
    /// Assert pending JSON remains read-only even after rendering, and rejected edits retire hits.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pending_json_and_rejected_draft_retire_the_previous_hit_layer() -> Result<(), String> {
        let mut owner = editor()?;
        let mut canvas = PublishedCanvas::default();
        let before = frame(&owner, PreviewMode::Appearance)?;
        canvas.publish(before, Ok::<(), ()>(())).checked()?;
        let handle = owner.open_json().checked()?;
        let text = owner.json_draft().checked()?.text().to_owned();
        let parse = owner.set_json_text(handle, text).checked()?;
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
        owner.finish_json_parse(parse).checked()?;
        canvas
            .publish(frame(&owner, PreviewMode::Appearance)?, Ok::<(), ()>(()))
            .checked()?;
        check!(
            !canvas.permits(frame(&owner, PreviewMode::Appearance)?),
            "even published pending JSON is read-only"
        );
        owner.discard_json().checked()?;
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
        canvas
            .publish(frame(&owner, PreviewMode::Appearance)?, Ok::<(), ()>(()))
            .checked()?;
        let mut widget = owner.preview().config().widgets.first().checked()?.clone();
        widget.gauge.min = widget.gauge.max;
        check!(owner.apply(Edit::UpdateWidget(widget)).is_err());
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));

        Ok(())
    }

    #[test]
    /// Assert only selection within unchanged rendered content can advance a canvas stamp.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn selecting_a_widget_preserves_drag_but_cannot_rebind_changed_view_or_config() -> Result<(), String> {
        let mut owner = editor()?;
        let mut canvas = PublishedCanvas::default();
        let before = frame(&owner, PreviewMode::Appearance)?;
        canvas.publish(before, Ok::<(), ()>(())).checked()?;
        let token = owner.begin_pointer(1, PointerTarget::Widget(2)).checked()?;
        let selected = frame(&owner, PreviewMode::Appearance)?;
        canvas.selected(before, selected);
        check!(canvas.permits(selected));
        owner.cancel_pointer(token).checked()?;
        check_eq!(owner.select(Selection { view: 2, widget: None }), Ok(owner.revision()));
        canvas.selected(selected, frame(&owner, PreviewMode::Appearance)?);
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));
        let published = frame(&owner, PreviewMode::Appearance)?;
        canvas.publish(published, Ok::<(), ()>(())).checked()?;
        check_eq!(owner.apply(Edit::SetReducedMotion(true)), Ok(owner.revision()));
        canvas.selected(published, frame(&owner, PreviewMode::Appearance)?);
        check!(!canvas.permits(frame(&owner, PreviewMode::Appearance)?));

        Ok(())
    }

    #[test]
    /// Assert resize failure blocks retained pixels and replacement editors cannot inherit authority.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn failed_resize_and_replaced_editor_cannot_reuse_old_pixel_authority() -> Result<(), String> {
        let mut owner = editor()?;
        let mut canvas = PublishedCanvas::default();
        let landscape = frame(&owner, PreviewMode::Appearance)?;
        canvas.publish(landscape, Ok::<(), ()>(())).checked()?;
        check_eq!(
            owner.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(owner.revision())
        );
        let portrait = frame(&owner, PreviewMode::Appearance)?;
        check!(!canvas.permits(portrait));
        check!(canvas.publish(portrait, Err("resize restoration")).is_err());
        check!(!canvas.permits(portrait));
        check!(
            !canvas.permits(landscape),
            "failure remains closed even if old pixels were restored"
        );
        canvas.publish(portrait, Ok::<(), ()>(())).checked()?;
        check!(canvas.permits(portrait));
        let replacement = Editor::new(owner.preview().config().clone()).checked()?;
        check!(!canvas.permits(frame(&replacement, PreviewMode::Appearance)?));

        Ok(())
    }
}
