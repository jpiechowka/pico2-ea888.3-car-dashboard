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
//! Offline catalogue filtering, binding projection and nonmutating navigation regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Offline catalogue filtering, binding projection and nonmutating navigation regressions.
    use dashboard_configurator::config::definition as config_definition;
    use dashboard_configurator::workspace::{CommandEffect, TabKey, Workspace, WorkspaceState};

    use super::fixture_checks::{Checked as _, check, check_eq};
    /// Checks retained version-one preferences and wraparound keyboard access to ECU Reference.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn reference_tab_extends_keyboard_navigation_without_changing_old_preferences() -> Result<(), String> {
        check_eq!(Workspace::ALL.len(), 6, "ECU Reference must be reachable");
        let (mut state, issue) =
            WorkspaceState::from_preferences(Some(r#"{"version":1,"active":"BuildFlash","expanded":[]}"#));
        check!(issue.is_none());
        state.focus(TabKey::Next);
        check_eq!(state.focused().label(), "ECU Reference");
        state.focus(TabKey::Next);
        check_eq!(state.focused(), Workspace::Views);
        state.focus(TabKey::Previous);
        check_eq!(state.focused().label(), "ECU Reference");

        Ok(())
    }

    use dashboard_configurator::config::{DEFINITIONS, DefinitionId};
    use dashboard_configurator::ecu_reference::{ENTRIES, MAX_QUERY_BYTES, ReferenceState, Section, Status};
    /// Checks multi-term case-insensitive filtering, conflicts and unknown selection preserve the open detail.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn searches_conflicts_and_filters_without_losing_selected_detail() -> Result<(), String> {
        let mut state = ReferenceState::default();
        for term in ["39c0", "boost", "DQ381", "GPF", "E5", "gear", "65535", "38EB"] {
            state.set_query(term);
            check!(!state.results().is_empty(), "missing {term}");
        }
        state.set_query("GEAR 210f");
        state.set_status(Some(Status::Conflict));
        check_eq!(state.results().len(), 1);
        let id = state.results().first().checked()?.id;
        check!(state.select(id));
        state.set_section(Some(Section::Vehicle));
        check!(state.results().is_empty());
        check_eq!(state.selected().id, id);
        check!(!state.select("does-not-exist"));
        check_eq!(state.selected().id, id);

        Ok(())
    }
    /// Checks UTF-8 truncation, all shipped definition links, unique IDs and documentary status boundaries.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn query_is_utf8_bounded_and_definition_links_are_total() -> Result<(), String> {
        let mut state = ReferenceState::default();
        state.set_query(&"\u{20ac}".repeat(500));
        check!(state.query().len() <= MAX_QUERY_BYTES);
        check!(state.truncated());
        for id in DEFINITIONS {
            state.open_definition(id);
            check_eq!(state.selected().definition, Some(id));
            check!(state.results().iter().any(|entry| entry.id == state.selected().id));
        }
        check!(ENTRIES.len() <= 64);
        check_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.status == Status::Implemented)
                .count(),
            4
        );
        check!(
            ENTRIES
                .iter()
                .all(|entry| !entry.id.is_empty() && entry.references.iter().all(|url| url.starts_with("https://")))
        );
        for (index, entry) in ENTRIES.iter().enumerate() {
            check!(!ENTRIES.get(..index).checked()?.iter().any(|other| other.id == entry.id));
        }
        state.open_definition(DefinitionId::ObdLambda24);
        check_eq!(state.selected().status, Status::Conflict);

        Ok(())
    }

    /// Checks navigation preserves invalid raw text, unfinished JSON, accepted identity and undo history.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn reference_navigation_keeps_raw_and_pending_json_without_an_undo_entry() -> Result<(), String> {
        use dashboard_configurator::config::default_config;
        use dashboard_configurator::editor::{Editor, RawField};
        use dashboard_configurator::workspace::{Command, dispatch};
        let mut editor = Editor::new(default_config()).checked()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::ControlHoldMilliseconds,
                "not a number".into(),
            ),
            Ok(editor.revision())
        );
        let before = (
            editor.stamp(),
            editor.selection(),
            editor.history_len(),
            editor.accepted_config_key(),
            editor.raw_fields().to_vec(),
        );
        let mut workspace = WorkspaceState::default();
        let stamp = editor.stamp();
        check!(matches!(
            dispatch(
                &mut editor,
                &mut workspace,
                Command::Navigate(Workspace::EcuReference),
                stamp,
            ),
            Ok(CommandEffect::Navigate(Workspace::EcuReference))
        ));
        check_eq!(
            (
                editor.stamp(),
                editor.selection(),
                editor.history_len(),
                editor.accepted_config_key(),
                editor.raw_fields().to_vec()
            ),
            before
        );
        let mut draft_editor = Editor::new(default_config()).checked()?;
        let handle = draft_editor.open_json().checked()?;
        let pending = "{\n  deliberately unfinished".to_owned();
        let parse_token = draft_editor.set_json_text(handle, pending.clone()).checked()?;
        check!(
            draft_editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        let draft_before = (
            draft_editor.stamp(),
            draft_editor.selection(),
            draft_editor.history_len(),
            draft_editor.accepted_config_key(),
        );
        let draft_stamp = draft_editor.stamp();
        check!(matches!(
            dispatch(
                &mut draft_editor,
                &mut workspace,
                Command::Navigate(Workspace::EcuReference),
                draft_stamp,
            ),
            Ok(CommandEffect::Navigate(Workspace::EcuReference))
        ));
        check!(matches!(
            dispatch(
                &mut draft_editor,
                &mut workspace,
                Command::Navigate(Workspace::Views),
                draft_stamp
            ),
            Ok(CommandEffect::Navigate(Workspace::Views))
        ));
        check_eq!(draft_editor.json_draft().checked()?.text(), pending);
        check_eq!(
            (
                draft_editor.stamp(),
                draft_editor.selection(),
                draft_editor.history_len(),
                draft_editor.accepted_config_key()
            ),
            draft_before
        );
        let encoded = workspace.preferences().checked()?;
        check!(WorkspaceState::from_preferences(Some(&encoded)).1.is_none());

        Ok(())
    }

    /// Checks textual service bytes and availability preserve authoritative catalogue metadata, including disabled and
    /// unresolved definitions.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn runtime_binding_details_are_read_only_and_preserve_unavailable_reasons() -> Result<(), String> {
        let mut state = ReferenceState::default();
        state.open_definition(DefinitionId::ObdVoltage42);
        let binding = state.selected().binding().checked()?;
        check_eq!(binding.request, "01 42");
        check!(binding.interpretation.contains("2 unsigned big-endian"));
        check!(binding.availability.contains("Generic"));
        state.open_definition(DefinitionId::ObdLambda24);
        check!(state.selected().binding().checked()?.availability.contains("scaling"));
        state.open_definition(DefinitionId::SimosMapMinusAmbient);
        check_eq!(state.selected().binding().checked()?.request, "22 39 C0 + 22 13 CA");
        state.open_definition(DefinitionId::Disabled);
        check_eq!(
            state.selected().binding().checked()?.availability,
            "Disabled; no acquisition"
        );
        for id in DEFINITIONS {
            state.open_definition(id);
            let selected_binding = state.selected().binding().checked()?;
            check!(!selected_binding.request.is_empty());
            check_eq!(selected_binding.interpretation, config_definition(id).interpretation);
        }

        Ok(())
    }
}
