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
//! Typed configuration diff, RFC6901 pointer and bounded summary regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Typed configuration diff, RFC6901 pointer and bounded summary regressions.
    use core::str::from_utf8;

    use dashboard_configurator::config::*;
    use dashboard_configurator::json_diff::{DiffKind, PointerSide, diff_configs, diff_json, pointer_segment};

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Equality emits no changes; one typed scalar change retains its actual indexed pointer and both values.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn equal_and_scalar_changes_compare_typed_values_at_real_pointers() -> Result<(), String> {
        let before = default_config();
        check!(diff_configs(&before, &before).checked()?.changes.is_empty());
        let mut after = before.clone();
        after.widgets.first_mut().checked()?.display.decimals = 3;
        let diff = diff_configs(&before, &after).checked()?;
        check_eq!(diff.omitted, 0);
        check_eq!(diff.changes.len(), 1);
        let entry = diff.changes.first().checked()?;
        check_eq!(entry.pointer, "/widgets/0/display/decimals");
        check_eq!(entry.kind, DiffKind::Changed);
        check!(entry.object_label.as_deref().checked()?.contains("widget 1"));
        check_eq!(entry.before.as_ref().checked()?.text, "2");
        check_eq!(entry.after.as_ref().checked()?.text, "3");

        Ok(())
    }

    #[test]
    /// Unique object removal/addition does not misreport shifted surviving objects as changed leaves.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn add_remove_and_shift_use_indexed_pointers_without_false_value_changes() -> Result<(), String> {
        let before = default_config();
        let mut after = before.clone();
        check_eq!(after.widgets.remove(0), *before.widgets.first().checked()?);
        let diff = diff_configs(&before, &after).checked()?;
        check_eq!(diff.changes.len(), 1);
        check_eq!(diff.changes.first().checked()?.kind, DiffKind::Removed);
        check_eq!(diff.changes.first().checked()?.pointer, "/widgets/0");
        check!(diff.changes.first().checked()?.after.is_none());
        let reverse_diff = diff_configs(&after, &before).checked()?;
        check_eq!(reverse_diff.changes.len(), 1);
        check_eq!(reverse_diff.changes.first().checked()?.kind, DiffKind::Added);
        check_eq!(reverse_diff.changes.first().checked()?.pointer, "/widgets/0");
        check!(reverse_diff.changes.first().checked()?.before.is_none());

        Ok(())
    }

    #[test]
    /// Stable IDs separate collection reorder from a changed leaf at its new candidate index.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn unique_ids_match_reorders_separately_from_leaf_changes() -> Result<(), String> {
        let mut before = default_config();
        before
            .views
            .push(View {
                orientation: None,
                id: 2,
                name: "SECOND".try_into().checked()?,
            })
            .checked()?;
        let mut after = before.clone();
        after.widgets.swap(0, 1);
        after.views.swap(0, 1);
        let diff = diff_configs(&before, &after).checked()?;
        check_eq!(diff.changes.len(), 2);
        check!(diff.changes.iter().all(|entry| entry.kind == DiffKind::Reordered));
        check_eq!(diff.changes.first().checked()?.pointer, "/views");
        check_eq!(diff.changes.get(1).checked()?.pointer, "/widgets");
        after.widgets.get_mut(1).checked()?.display.decimals = 1;
        let reordered_diff = diff_configs(&before, &after).checked()?;
        check_eq!(reordered_diff.changes.len(), 3);
        check!(
            reordered_diff
                .changes
                .iter()
                .any(|entry| entry.pointer == "/widgets/1/display/decimals" && entry.kind == DiffKind::Changed)
        );

        Ok(())
    }

    #[test]
    /// Duplicate IDs force ambiguous indexed changes rather than asserting unique object correspondence.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn duplicate_ids_fall_back_to_ambiguous_indexed_entries() -> Result<(), String> {
        let before = default_config();
        let mut after = before.clone();
        after.widgets.get_mut(1).checked()?.id = after.widgets.first().checked()?.id;
        after.widgets.get_mut(1).checked()?.display.decimals = 1;
        let diff = diff_configs(&before, &after).checked()?;
        check_eq!(diff.changes.len(), 2);
        check!(diff.changes.iter().all(|entry| entry.kind == DiffKind::Ambiguous));
        check!(diff.changes.iter().any(|entry| entry.pointer == "/widgets/1/id"));
        check!(
            diff.changes
                .iter()
                .any(|entry| entry.pointer == "/widgets/1/display/decimals")
        );
        check!(diff_configs(&after, &after).checked()?.changes.is_empty());

        Ok(())
    }

    #[test]
    /// Ambiguous tail additions/removals point to the side where the object actually exists and use its UI label.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ambiguous_tail_pointers_identify_the_present_document_and_displayed_side() -> Result<(), String> {
        let accepted = default_config();
        let mut shorter = accepted.clone();
        check_eq!(shorter.widgets.pop().as_ref(), accepted.widgets.last());
        let mut removed = shorter.clone();
        removed.widgets.get_mut(1).checked()?.id = removed.widgets.first().checked()?.id;
        let mut added = accepted.clone();
        added.widgets.get_mut(1).checked()?.id = added.widgets.first().checked()?.id;
        let pointer = format!("/widgets/{}", accepted.widgets.len() - 1);
        for (before, after, side, label) in [
            (&accepted, &removed, PointerSide::Accepted, "Pointer in accepted JSON"),
            (&shorter, &added, PointerSide::Candidate, "Pointer in candidate JSON"),
        ] {
            let before_json = serde_json::to_value(before).checked()?;
            let after_json = serde_json::to_value(after).checked()?;
            let diff = diff_configs(before, after).checked()?;
            let entry = diff.changes.iter().find(|entry| entry.pointer == pointer).checked()?;
            check_eq!(
                entry.kind,
                DiffKind::Ambiguous,
                "duplicate IDs still require indexed ambiguity"
            );
            check_eq!(entry.pointer_side(), side);
            check_eq!(
                entry.pointer_side().label(),
                label,
                "UI consumes this exact shared label"
            );
            check_eq!(entry.before.is_some(), before_json.pointer(&entry.pointer).is_some());
            check_eq!(entry.after.is_some(), after_json.pointer(&entry.pointer).is_some());
            match side {
                PointerSide::Accepted => {
                    check!(entry.before.is_some());
                    check!(entry.after.is_none());
                    check!(before_json.pointer(&entry.pointer).checked()?.is_object());
                    check!(after_json.pointer(&entry.pointer).is_none());
                }
                PointerSide::Candidate => {
                    check!(entry.before.is_none());
                    check!(entry.after.is_some());
                    check!(before_json.pointer(&entry.pointer).is_none());
                    check!(after_json.pointer(&entry.pointer).checked()?.is_object());
                }
            }
        }

        Ok(())
    }

    #[test]
    /// RFC6901 escapes tilde before slash, preserving literal escape-looking text and empty segments.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pointer_segments_escape_tilde_and_slash_once() -> Result<(), String> {
        check_eq!(pointer_segment("a~/b"), "a~0~1b");
        check_eq!(pointer_segment("~1/~0"), "~01~1~00");
        check_eq!(pointer_segment(""), "");

        Ok(())
    }

    #[test]
    /// Duplicate/unknown keys, scalar type drift and oversized original bytes fail before any semantic diff.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn strict_original_byte_parse_precedes_diff_and_rejects_type_changes() -> Result<(), String> {
        let before = default_config();
        let text = serde_json::to_string(&before).checked()?;
        let version_field = format!("\"version\":{VERSION}");
        for bad in [
            text.replacen(&version_field, &format!("{version_field},{version_field}"), 1),
            text.replacen("\"decimals\":2", "\"decimals\":2,\"decimals\":3", 1),
            text.replacen("\"decimals\":2", "\"decimals\":\"2\"", 1),
            text.replacen("\"decimals\":2", "\"decimals\":2,\"unknown\":0", 1),
        ] {
            check!(bad != text);
            check!(matches!(
                diff_json(&before, bad.as_bytes()),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        check_eq!(
            diff_json(&before, &vec![b' '; MAX_JSON_BYTES + 1]),
            Err(ConfigError::Length)
        );

        Ok(())
    }

    #[test]
    /// Large added objects produce UTF-8 summaries at most 256 bytes with explicit truncation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn large_subtree_summaries_are_bounded_and_flagged() -> Result<(), String> {
        let mut before = default_config();
        let after = before.clone();
        check_eq!(before.widgets.remove(0), *after.widgets.first().checked()?);
        let diff = diff_configs(&before, &after).checked()?;
        let summary = diff.changes.first().checked()?.after.as_ref().checked()?;
        check!(summary.text.len() <= 256);
        check!(summary.truncated);
        check!(from_utf8(summary.text.as_bytes()).is_ok());

        Ok(())
    }

    #[test]
    /// The 513-change fixture retains exactly 512 paths and reports the one omitted change.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn retained_paths_stop_at_512_but_omitted_count_is_exact() -> Result<(), String> {
        let mut before = default_config();
        let exemplar = before.widgets.first().checked()?.clone();
        before.widgets.clear();
        for id in 1..=64 {
            let mut widget = exemplar.clone();
            widget.id = id;
            before.widgets.push(widget).checked()?;
        }
        let mut after = before.clone();
        for widget in &mut after.widgets {
            widget.display.decimals = 3;
            widget.display.graph = !widget.display.graph;
            widget.display.average = !widget.display.average;
            widget.display.extrema = !widget.display.extrema;
            widget.display.trend = (!widget.display.trend.enabled()).into();
            widget.warning.enabled = !widget.warning.enabled;
            widget.warning.advanced.trigger_high += 1.0;
            widget.placement.row = 1;
        }
        after.reduced_motion = true;
        check!(serde_json::to_vec(&after).checked()?.len() <= MAX_JSON_BYTES);
        let diff = diff_configs(&before, &after).checked()?;
        check_eq!(diff.changes.len(), 512);
        check_eq!(diff.omitted, 1);

        Ok(())
    }
}
