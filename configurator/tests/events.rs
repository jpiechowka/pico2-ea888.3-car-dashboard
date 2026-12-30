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
//! Bounded event retention, console admission and state-transition notice regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Bounded event retention, console admission and state-transition notice regressions.
    use core::str::from_utf8;

    use dashboard_config_tools::project::MAX_PROJECT_BYTES;
    use dashboard_configurator::config::MAX_JSON_BYTES;
    use dashboard_configurator::editor::EditorError;
    use dashboard_configurator::event_adapters::*;
    use dashboard_configurator::events::*;
    use dashboard_configurator::simulator::InputOutcome;
    use dashboard_core::samples::SampleError;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Display labels remain readable while serialized category tags retain protocol identity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn event_categories_have_readable_labels_without_changing_wire_tags() -> Result<(), String> {
        check_eq!(Category::ImportExport.label(), "Import / export");
        check_eq!(Category::HostTools.label(), "Host tools");
        check_eq!(Category::Editor.label(), "Editor");
        let encoded = serde_json::to_string(&Category::ImportExport).checked()?;
        check_eq!(encoded, "\"ImportExport\"");

        Ok(())
    }

    /// Returns an editor acceptance fixture borrowing `message`, with `severity` and monotonic `elapsed_ms`; the wall
    /// clock and subject are absent.
    fn input(
        message: &str,
        severity: Severity,
        elapsed_ms: u64,
    ) -> EventInput<'_> {
        EventInput {
            category: Category::Editor,
            severity,
            code: "editor.accepted",
            subject: None,
            message,
            elapsed_ms,
            wall_clock_ms: None,
        }
    }

    #[test]
    /// The 512-record ring reports eviction separately from filtering limits and retires the evicted sequence.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rolling_storage_reports_eviction_and_exact_filtered_omissions() -> Result<(), String> {
        let mut store = EventStore::default();
        let anchor = store.record(input("old", Severity::Info, 0)).checked()?.seq;
        for n in 1..513 {
            let receipt = store
                .record(input(&format!("event {n}"), Severity::Info, n))
                .checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        let snapshot = store.snapshot(&EventFilter::new("event").limit(3));
        check_eq!(snapshot.records().len(), 3);
        check_eq!(snapshot.matching(), 512);
        check_eq!(snapshot.omitted(), 509);
        check_eq!(snapshot.oldest().checked()?.get(), 2);
        check_eq!(snapshot.newest().checked()?.get(), 513);
        check_eq!(snapshot.counters().dropped.value, 1);
        check_eq!(snapshot.counters().inserted.value, 513);
        check!(!store.contains(anchor));
        check_eq!(snapshot.records().first().checked()?.message, "event 1");

        Ok(())
    }

    #[test]
    /// Message and subject truncation preserves UTF-8 boundaries and distinguishes exact-capacity input from
    /// truncation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn utf8_message_and_subject_caps_preserve_boundaries_and_flags() -> Result<(), String> {
        for tail in ["\u{e9}", "\u{20ac}", "\u{1f980}"] {
            let mut store = EventStore::default();
            let message = format!("{}{}", "x".repeat(511), tail);
            let subject = format!("{}{}", "s".repeat(127), tail);
            let mut event = input(&message, Severity::Error, 1);
            event.subject = Some(&subject);
            let seq = store.record(event).checked()?.seq;
            let retained = store.get(seq).checked()?;
            check_eq!(retained.message.len(), 511);
            check_eq!(retained.subject.as_ref().checked()?.len(), 127);
            check!(retained.message_truncated && retained.subject_truncated);
        }
        let mut store = EventStore::default();
        let message = "\u{1f980}".repeat(128);
        let seq = store.record(input(&message, Severity::Info, 0)).checked()?.seq;
        check_eq!(store.get(seq).checked()?.message.len(), 512);
        check!(!store.get(seq).checked()?.message_truncated);

        Ok(())
    }

    #[test]
    /// Identical errors share sequence/count, while category, severity, code, subject or message changes create
    /// distinct records.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn exact_errors_coalesce_but_all_key_differences_remain_visible() -> Result<(), String> {
        let mut store = EventStore::default();
        let first = store.record(input("failure", Severity::Error, 10)).checked()?;
        let repeat = store.record(input("failure", Severity::Error, 20)).checked()?;
        check_eq!(repeat.kind, RecordKind::Repeated);
        check_eq!(repeat.seq, first.seq);
        check_eq!(repeat.console, ConsoleDisposition::Coalesced);
        let record = store.get(first.seq).checked()?;
        check_eq!(record.count.value, 2);
        check_eq!(record.elapsed_ms, 10);
        check_eq!(record.last_elapsed_ms, 20);
        for variant in 0_i32..5_i32 {
            let mut next = input("failure", Severity::Error, 30);
            match variant {
                0_i32 => next.category = Category::Storage,
                1_i32 => next.severity = Severity::Warn,
                2_i32 => next.code = "editor.rejected",
                3_i32 => next.subject = Some(""),
                _ => next.message = "different failure",
            }
            check_eq!(store.record(next).checked()?.kind, RecordKind::Inserted);
        }
        check_eq!(store.snapshot(&EventFilter::default()).records().len(), 6);
        check_eq!(store.counters().repeated.value, 1);

        Ok(())
    }

    #[test]
    /// The 64-key coalescer and 512-record ring independently retire old repeat identities.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn oldest_coalescer_key_is_evicted_and_event_eviction_removes_keys() -> Result<(), String> {
        let mut store = EventStore::default();
        for n in 0..65 {
            let receipt = store
                .record(input(&format!("failure {n}"), Severity::Error, n))
                .checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        check_eq!(
            store.record(input("failure 0", Severity::Error, 70)).checked()?.kind,
            RecordKind::Inserted
        );
        check_eq!(
            store.record(input("failure 64", Severity::Error, 71)).checked()?.kind,
            RecordKind::Repeated
        );
        for n in 0_i32..512_i32 {
            let receipt = store
                .record(input(&format!("routine {n}"), Severity::Info, 80))
                .checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        check_eq!(
            store.record(input("failure 64", Severity::Error, 90)).checked()?.kind,
            RecordKind::Inserted
        );

        Ok(())
    }

    #[test]
    /// Truncated messages or subjects cannot establish exact repeat identity, including repeated oversized input.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn truncated_causes_never_claim_exact_equality_even_for_same_oversized_input() -> Result<(), String> {
        let mut store = EventStore::default();
        let prefix = "x".repeat(512);
        for message in [format!("{prefix}a"), format!("{prefix}b"), format!("{prefix}a")] {
            check_eq!(
                store.record(input(&message, Severity::Error, 0)).checked()?.kind,
                RecordKind::Inserted
            );
        }
        let subject = "s".repeat(129);
        for _ in 0_i32..2_i32 {
            let mut event = input("same", Severity::Warn, 1);
            event.subject = Some(&subject);
            check_eq!(store.record(event).checked()?.kind, RecordKind::Inserted);
        }
        check_eq!(store.counters().repeated.value, 0);

        Ok(())
    }

    #[test]
    /// Clearing visible history preserves sequence monotonicity, lifetime counters and console rate limits.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn clear_keeps_sequence_counters_and_console_rate_lineage() -> Result<(), String> {
        let mut store = EventStore::default();
        store.set_debug_console(true);
        for _ in 0_i32..10_i32 {
            check_eq!(
                store.record(input("trace", Severity::Trace, 0)).checked()?.console,
                ConsoleDisposition::Emit
            );
        }
        let before = store.snapshot(&EventFilter::default()).newest().checked()?;
        store.clear();
        check!(store.snapshot(&EventFilter::default()).records().is_empty());
        let outcome = store.record(input("trace", Severity::Debug, 0)).checked()?;
        check!(outcome.seq.get() > before.get());
        check_eq!(outcome.console, ConsoleDisposition::RateLimited);
        check_eq!(store.counters().inserted.value, 12); // ten originals, new debug, Info summary

        Ok(())
    }

    #[test]
    /// Debug/Trace share ten console emissions per second; suppressed rows produce a retained summary without limiting
    /// warnings.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn debug_trace_share_opt_in_rolling_budget_and_info_summaries_stay_retained() -> Result<(), String> {
        let mut store = EventStore::default();
        check_eq!(
            store.record(input("debug", Severity::Debug, 0)).checked()?.console,
            ConsoleDisposition::RetainedOnly
        );
        store.set_debug_console(true);
        for n in 0_i32..10_i32 {
            let severity = if n & 1_i32 == 0_i32 {
                Severity::Debug
            } else {
                Severity::Trace
            };
            check_eq!(
                store.record(input("debug", severity, 0)).checked()?.console,
                ConsoleDisposition::Emit
            );
        }
        for ms in [0, 999] {
            check_eq!(
                store.record(input("debug", Severity::Debug, ms)).checked()?.console,
                ConsoleDisposition::RateLimited
            );
        }
        check_eq!(
            store.record(input("debug", Severity::Trace, 1000)).checked()?.console,
            ConsoleDisposition::Emit
        );
        let snapshot = store.snapshot(&EventFilter::new("rate limit"));
        check_eq!(snapshot.records().len(), 1);
        check_eq!(snapshot.records().first().checked()?.severity, Severity::Info);
        check_eq!(snapshot.records().first().checked()?.count.value, 2);
        check_eq!(snapshot.counters().console_suppressed.value, 2);
        check_eq!(
            store.record(input("visible", Severity::Warn, 1000)).checked()?.console,
            ConsoleDisposition::Emit
        );
        check_eq!(
            store
                .record(input("visible error", Severity::Error, 1000))
                .checked()?
                .console,
            ConsoleDisposition::Emit
        );

        Ok(())
    }

    #[test]
    /// Backward elapsed time cannot reopen console allowance or regress repeat time; wall-clock observations remain
    /// independent.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn backward_elapsed_and_wall_clocks_cannot_rewind_history_or_reopen_console() -> Result<(), String> {
        let mut store = EventStore::default();
        store.set_debug_console(true);
        for _ in 0_i32..10_i32 {
            let receipt = store.record(input("debug", Severity::Debug, 1000)).checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        check_eq!(
            store.record(input("debug", Severity::Debug, 0)).checked()?.console,
            ConsoleDisposition::RateLimited
        );
        let first = store.record(input("cause", Severity::Error, 2000)).checked()?.seq;
        let mut next = input("cause", Severity::Error, 1);
        next.wall_clock_ms = Some(-1);
        let receipt = store.record(next).checked()?;
        check!(store.get(receipt.seq).is_some());
        check_eq!(store.get(first).checked()?.last_elapsed_ms, 2000);
        check_eq!(store.get(first).checked()?.last_wall_clock_ms, Some(-1));

        Ok(())
    }

    #[test]
    /// Rejected event codes leave sequence, elapsed-time baseline and console emission budget untouched.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_codes_do_not_consume_identity_or_console_allowance() -> Result<(), String> {
        let mut store = EventStore::default();
        store.set_debug_console(true);
        for code in ["", "ABC", "white space", "\u{e9}", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"] {
            let mut event = input("debug", Severity::Debug, 9000);
            event.code = code;
            check_eq!(store.record(event), Err(EventError::InvalidCode));
        }
        let outcome = store.record(input("debug", Severity::Debug, 0)).checked()?;
        check_eq!(outcome.seq.get(), 1);
        check_eq!(outcome.console, ConsoleDisposition::Emit);
        check_eq!(store.get(outcome.seq).checked()?.elapsed_ms, 0);

        Ok(())
    }

    #[test]
    /// JSONL escapes control bytes and round-trips full-width timestamps, preserving an absent wall clock as null.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn jsonl_escapes_control_data_and_keeps_exact_integer_and_optional_timestamps() -> Result<(), String> {
        let mut store = EventStore::default();
        let message = "<script>\"\\\n\r\0\u{1f980}";
        let mut event = input(message, Severity::Info, u64::MAX);
        event.wall_clock_ms = Some(i64::MIN);
        let receipt = store.record(event).checked()?;
        check!(store.get(receipt.seq).is_some());
        let absent_receipt = store
            .record(input("absent clock", Severity::Info, u64::MAX))
            .checked()?;
        check!(store.get(absent_receipt.seq).is_some());
        let bytes = store.snapshot(&EventFilter::default()).jsonl().checked()?;
        let lines = from_utf8(&bytes).checked()?.lines().collect::<Vec<_>>();
        check_eq!(lines.len(), 2);
        let json: serde_json::Value = serde_json::from_str(lines.first().checked()?).checked()?;
        check_eq!(*json.get("message").checked()?, message);
        check_eq!(json.get("elapsed_ms").checked()?.as_u64(), Some(u64::MAX));
        check_eq!(json.get("wall_clock_ms").checked()?.as_i64(), Some(i64::MIN));
        let absent: serde_json::Value = serde_json::from_str(lines.get(1).checked()?).checked()?;
        check!(absent.get("wall_clock_ms").checked()?.is_null());
        check!(!bytes.contains(&0));
        check!(bytes.len() <= 2 * 1024 * 1024);

        Ok(())
    }

    #[test]
    /// Case-insensitive search composes with category/severity filters and reports bounded-query truncation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn severity_category_and_bounded_search_filter_retained_records() -> Result<(), String> {
        let mut store = EventStore::default();
        for severity in [Severity::Info, Severity::Warn, Severity::Error] {
            let receipt = store.record(input("Mixed CASE", severity, 0)).checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        let snapshot = store.snapshot(
            &EventFilter::new("mixed case")
                .minimum(Severity::Warn)
                .category(Category::Editor),
        );
        check_eq!(snapshot.matching(), 2);
        check_eq!(snapshot.omitted(), 0);
        check_eq!(snapshot.records().first().checked()?.severity, Severity::Warn);
        check!(EventFilter::new(&"\u{1f980}".repeat(33)).query_truncated());

        Ok(())
    }

    #[test]
    /// Serialization escape expansion can exceed the two-MiB export cap; failure returns no partial document.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn escape_expansion_can_exceed_jsonl_limit_and_returns_no_partial_success() -> Result<(), String> {
        let mut store = EventStore::default();
        let message = "\0".repeat(512);
        let subject = "\0".repeat(128);
        for _ in 0_i32..512_i32 {
            let mut event = input(&message, Severity::Info, u64::MAX);
            event.subject = Some(&subject);
            event.wall_clock_ms = Some(i64::MIN);
            let receipt = store.record(event).checked()?;
            check!(store.get(receipt.seq).is_some());
        }
        check_eq!(
            store.snapshot(&EventFilter::default()).jsonl(),
            Err(JsonlError::TooLarge)
        );
        let smaller = store.snapshot(&EventFilter::default().limit(1)).jsonl().checked()?;
        check!(smaller.len() < 2 * 1024 * 1024);

        Ok(())
    }

    /// In-memory console sink retaining emitted rows for adapter assertions.
    #[derive(Default)]
    struct CapturedConsole(
        /// Emission-order severity and formatted text pairs.
        Vec<(Severity, String)>,
    );
    impl ConsoleSink for CapturedConsole {
        /// Appends `text` with `severity` to the captured console rows.
        fn write(
            &mut self,
            severity: Severity,
            text: &str,
        ) {
            self.0.push((severity, text.to_owned()));
        }
    }

    #[test]
    /// Console output follows current store admission, opt-in settings and repeat/rate suppression.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn adapter_emits_only_current_store_admission_and_disabled_console_is_quiet() -> Result<(), String> {
        let mut store = EventStore::default();
        let mut console = CapturedConsole::default();
        let receipt = emit(&mut store, &mut console, false, input("off", Severity::Error, 0)).checked()?;
        check!(store.get(receipt.seq).is_some());
        check!(console.0.is_empty());
        let info_receipt = emit(&mut store, &mut console, true, input("info", Severity::Info, 1)).checked()?;
        check!(store.get(info_receipt.seq).is_some());
        let warn_receipt = emit(&mut store, &mut console, true, input("warn", Severity::Warn, 2)).checked()?;
        check!(store.get(warn_receipt.seq).is_some());
        let repeated_warning = emit(&mut store, &mut console, true, input("warn", Severity::Warn, 3)).checked()?;
        check!(store.get(repeated_warning.seq).is_some());
        check_eq!(console.0.len(), 1);
        check_eq!(store.counters().repeated.value, 1);
        store.set_debug_console(true);
        for n in 0..12 {
            let debug_receipt =
                emit(&mut store, &mut console, true, input("debug", Severity::Debug, 4 + n)).checked()?;
            check!(store.get(debug_receipt.seq).is_some());
        }
        check_eq!(console.0.len(), 11);
        check_eq!(store.counters().console_suppressed.value, 2);
        check!(store.snapshot(&EventFilter::new("rate limit")).matching() > 0);

        Ok(())
    }

    #[test]
    /// Console formatting removes row-control characters while retained event payloads preserve the original text.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn console_control_characters_cannot_forge_another_row() -> Result<(), String> {
        let mut store = EventStore::default();
        let mut console = CapturedConsole::default();
        let receipt = emit(
            &mut store,
            &mut console,
            true,
            input("<script>%s\n\r\u{1b} \u{3bb}", Severity::Error, 0),
        )
        .checked()?;
        check!(store.get(receipt.seq).is_some());
        let text = &console.0.first().checked()?.1;
        check!(text.contains("<script>%s"));
        check!(text.contains("\u{3bb}"));
        check!(!text.contains('\n') && !text.contains('\r') && !text.contains('\u{1b}'));
        check_eq!(
            store
                .snapshot(&EventFilter::default())
                .records()
                .first()
                .checked()?
                .message,
            "<script>%s\n\r\u{1b} \u{3bb}"
        );

        Ok(())
    }

    #[test]
    /// Draft, preference and preset storage track independent failures and emit each recovery once.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn storage_areas_fail_and_recover_independently() -> Result<(), String> {
        use dashboard_configurator::editor::StorageFailure;
        let mut adapter = AdapterState::default();
        let draft = adapter
            .storage(StorageArea::Draft, Err(StorageIssue::Failure(StorageFailure::Quota)))
            .checked()?;
        check_eq!(draft.category, Category::Storage);
        check_eq!(draft.severity, Severity::Warn);
        check!(
            adapter
                .storage(StorageArea::Preferences, Err(StorageIssue::Corrupt))
                .is_some()
        );
        check!(
            adapter
                .storage(StorageArea::Presets, Err(StorageIssue::Conflict))
                .is_some()
        );
        check!(adapter.storage(StorageArea::Draft, Ok(())).is_some());
        check!(adapter.storage(StorageArea::Draft, Ok(())).is_none());
        check!(adapter.storage(StorageArea::Preferences, Ok(())).is_some());
        check!(adapter.storage(StorageArea::Presets, Ok(())).is_some());

        Ok(())
    }

    #[test]
    /// Import notices expose bounded failure reasons and format-specific byte caps without echoing rejected private
    /// payloads.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn import_mapping_retains_fixed_rejection_reasons_without_input_content() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, EditorError, ImportFormat};
        let mut editor = Editor::try_default().checked()?;
        let token = editor.begin_import().checked()?;
        let error = editor
            .complete_import(token, ImportFormat::Json, br#"{"secret":"CAPABILITY_ENV_C:\\private"}"#)
            .err()
            .checked()?;
        let rejected = import_outcome(Err(ImportFailure::Rejected(error)));
        check_eq!(rejected.category, Category::ImportExport);
        check_eq!(rejected.severity, Severity::Warn);
        check!(!rejected.message.contains("CAPABILITY") && !rejected.message.contains("private"));
        for (limit_bytes, expected) in [(MAX_PROJECT_BYTES, "9437184"), (MAX_JSON_BYTES, "131072")] {
            let notice = import_outcome(Err(ImportFailure::TooLarge { limit_bytes }));
            check_eq!(
                notice.message,
                format!("Import exceeds its {expected} byte size limit; document unchanged")
            );
            check_eq!(notice.code, "import.rejected");
            check_eq!(notice.severity, Severity::Warn);
        }
        check!(import_outcome(Err(ImportFailure::Read)).message.contains("read"));
        check!(
            import_outcome(Err(ImportFailure::Rejected(EditorError::JsonPending)))
                .message
                .contains("pending")
        );
        Ok(())
    }

    #[test]
    /// Validation notices track validity transitions; repeated invalid typing and selection changes do not imply
    /// accepted edits.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn repeated_invalid_keystrokes_and_navigation_emit_no_acceptance() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, RawField, Selection};
        let mut editor = Editor::try_default().checked()?;
        let before = editor.has_invalid_draft();
        let token = editor.field_token();
        check_eq!(
            editor.set_raw(token, RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        check!(validation_transition(before, editor.has_invalid_draft()).is_some());
        let updated_token = editor.field_token();
        check_eq!(
            editor.set_raw(updated_token, RawField::ControlHoldMilliseconds, "bad again".into()),
            Ok(editor.revision())
        );
        check!(validation_transition(true, editor.has_invalid_draft()).is_none());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check!(validation_transition(true, editor.has_invalid_draft()).is_some());
        let accepted = editor.accepted_config_key();
        check_eq!(
            editor.select(Selection {
                view: editor.selection().view,
                widget: None,
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.accepted_config_key(), accepted);
        check!(validation_transition(false, false).is_none());
        Ok(())
    }

    #[test]
    /// Synthetic quality and control changes emit notices, while unchanged observations and routine advancement stay
    /// quiet.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn simulator_changes_use_shared_quality_control_and_reset_state() -> Result<(), String> {
        use dashboard_configurator::config::ButtonId;
        use dashboard_configurator::editor::Editor;
        use dashboard_configurator::simulator::ControlSimulator;
        use dashboard_core::samples::{Quality, SensorId};
        let editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        let before = SimulationObservation::capture(&sim);
        sim.advance_to(sim.now_ms() + 250, Some([1., 90., 95., 80., 30., 700., 13.8, 1.]));
        let normal = SimulationObservation::capture(&sim);
        check!(!simulation_changes(&before, &normal).is_empty());
        sim.advance_to(sim.now_ms() + 250, Some([1., 90., 95., 80., 30., 700., 13.8, 1.]));
        check!(simulation_changes(&normal, &SimulationObservation::capture(&sim)).is_empty());
        let before_fault = SimulationObservation::capture(&sim);
        sim.inject_fault(SensorId::Oil, Quality::TransportError, sim.now_ms() + 1);
        let changes = simulation_changes(&before_fault, &SimulationObservation::capture(&sim));
        check!(
            changes
                .iter()
                .any(|event| event.code == "simulation.quality" && event.subject == Some("OIL"))
        );
        let before_tap = SimulationObservation::capture(&sim);
        sim.tap(ButtonId::AGp12);
        check!(!simulation_changes(&before_tap, &SimulationObservation::capture(&sim)).is_empty());
        let before_advance = SimulationObservation::capture(&sim);
        sim.advance(10);
        check!(simulation_changes(&before_advance, &SimulationObservation::capture(&sim)).is_empty());
        Ok(())
    }

    #[test]
    /// Rendering lanes independently emit first failure and one recovery, suppressing routine success and repeated
    /// failure.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn routine_renderer_success_is_quiet_and_failure_recovers_once() -> Result<(), String> {
        let mut adapter = AdapterState::default();
        check!(adapter.render(RenderLane::Appearance, true).is_none());
        check!(adapter.render(RenderLane::Appearance, false).is_some());
        check!(adapter.render(RenderLane::Appearance, false).is_none());
        check!(adapter.render(RenderLane::Simulation, true).is_none());
        check!(adapter.render(RenderLane::Appearance, true).is_some());
        check!(adapter.render(RenderLane::Appearance, true).is_none());
        check_eq!(frame_completion_error().severity, Severity::Error);

        Ok(())
    }

    #[test]
    /// Paused history counts new insertions and reports an evicted anchor; resuming or clearing does not reuse
    /// sequences.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn paused_log_counts_insertions_and_reports_anchor_eviction_without_identity_reset() -> Result<(), String> {
        let mut store = EventStore::default();
        let receipt = store.record(input("anchor", Severity::Info, 0)).checked()?;
        check!(store.get(receipt.seq).is_some());
        let mut pause = PauseState::default();
        pause.pause(&store.snapshot(&EventFilter::default()));
        for n in 0..512 {
            let new_receipt = store.record(input("new", Severity::Info, n + 1)).checked()?;
            check!(store.get(new_receipt.seq).is_some());
        }
        let report = pause.report(&store);
        check!(report.gap);
        check_eq!(report.new_events.value, 512);
        check_eq!(report.anchor.checked()?.get(), 2);
        pause.resume();
        check!(!pause.report(&store).gap);
        let newest = store.snapshot(&EventFilter::default()).newest().checked()?;
        store.clear();
        let after = store.record(input("after clear", Severity::Info, 600)).checked()?;
        check!(after.seq.get() > newest.get());

        Ok(())
    }

    #[test]
    /// Wall-clock conversion rejects nonfinite, fractional and out-of-range values while retaining exact signed
    /// timestamps.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn malformed_browser_wall_clock_never_saturates_into_plausible_timestamp() -> Result<(), String> {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 2.0_f64.powi(63), 1.5_f64] {
            check_eq!(checked_wall_clock(value), None);
        }
        check_eq!(checked_wall_clock(-(2.0_f64.powi(63))), Some(i64::MIN));
        check_eq!(checked_wall_clock(1_797_000_000_000.), Some(1_797_000_000_000));

        Ok(())
    }

    #[test]
    /// Clipboard, download and serialization failures map to bounded warning notices without local path details.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn transfer_failures_are_bounded_fixed_events_not_recursive_exports() -> Result<(), String> {
        for failure in [
            TransferFailure::Clipboard,
            TransferFailure::Download,
            TransferFailure::Serialization,
        ] {
            let notice = transfer_failure(failure);
            check_eq!(notice.severity, Severity::Warn);
            check!(notice.message.len() <= 512);
            check!(!notice.message.contains("C:\\"));
        }

        Ok(())
    }

    #[test]
    /// A field session reports its last accepted revision once and cannot attribute an unrelated transaction to itself.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn field_commit_is_deferred_and_external_replacement_cannot_claim_the_field() -> Result<(), String> {
        use dashboard_configurator::editor::{Edit, Editor, RawField};
        let mut editor = Editor::try_default().checked()?;
        let mut commit = FieldCommit::begin(&editor);
        for text in ["600", "700", "800"] {
            let before = editor.accepted_config_key();
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, text.into()),
                Ok(editor.revision())
            );
            commit.observe(before, &editor);
        }
        check_eq!(commit.finish(&editor), Some(editor.accepted_revision()));
        check_eq!(commit.finish(&editor), None);
        let mut second_commit = FieldCommit::begin(&editor);
        let before = editor.accepted_config_key();
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "900".into()),
            Ok(editor.revision())
        );
        second_commit.observe(before, &editor);
        check_eq!(
            editor.apply(Edit::SetBootView(editor.selection().view)),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "1000".into()),
            Ok(editor.revision())
        );
        check_eq!(second_commit.finish(&editor), None);
        Ok(())
    }

    #[test]
    /// Wrong or duplicate frame completion emits rejection without changing completed warning or LED state.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn mapped_completion_rejection_preserves_real_presented_state() -> Result<(), String> {
        use dashboard_configurator::editor::Editor;
        use dashboard_configurator::preview::Preview;
        use dashboard_configurator::simulator::ControlSimulator;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        let mut preview = Preview::new();
        let submitted = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview
                .render_simulation_submitted(&mut sim, submitted)
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let before = (sim.completed_warning(), sim.led_duty());
        let rejected = complete_simulation_frame(
            &mut sim,
            FrameToken {
                buffer: BufferId::First,
                sequence: 2,
            },
        )
        .err()
        .checked()?;
        check_eq!(rejected.category, Category::Rendering);
        check_eq!((sim.completed_warning(), sim.led_duty()), before);
        check!(complete_simulation_frame(&mut sim, submitted).is_ok());
        check!(complete_simulation_frame(&mut sim, submitted).is_err());
        Ok(())
    }

    #[test]
    /// Reset request and owner acknowledgment produce separate notices; duplicate acknowledgment is silent.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn mapped_reset_request_and_acknowledgment_follow_real_owner() -> Result<(), String> {
        use dashboard_configurator::config::ButtonId;
        use dashboard_configurator::editor::Editor;
        use dashboard_configurator::simulator::ControlSimulator;
        let editor = Editor::try_default().checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        let before = SimulationObservation::capture(&sim);
        sim.tap(ButtonId::BGp13);
        let pending = SimulationObservation::capture(&sim);
        check!(
            simulation_changes(&before, &pending)
                .iter()
                .any(|event| event.code == "simulation.reset_requested")
        );
        sim.acknowledge_reset();
        check!(
            simulation_changes(&pending, &SimulationObservation::capture(&sim))
                .iter()
                .any(|event| event.code == "simulation.reset_ack")
        );
        let before_ack = SimulationObservation::capture(&sim);
        sim.acknowledge_reset();
        check!(simulation_changes(&before_ack, &SimulationObservation::capture(&sim)).is_empty());
        Ok(())
    }

    #[test]
    /// Changed rendering failure causes remain visible before a single successful recovery notice.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn distinct_renderer_failures_remain_visible_before_recovery() -> Result<(), String> {
        let mut adapter = AdapterState::default();
        let first = adapter
            .render_result(RenderLane::Appearance, Err(RenderIssue::CanvasAllocation))
            .checked()?;
        check!(
            adapter
                .render_result(RenderLane::Appearance, Err(RenderIssue::CanvasAllocation))
                .is_none()
        );
        let second = adapter
            .render_result(RenderLane::Appearance, Err(RenderIssue::CanvasDraw))
            .checked()?;
        check!(first.message != second.message);
        check!(adapter.render_result(RenderLane::Appearance, Ok(())).is_some());
        check!(adapter.render_result(RenderLane::Appearance, Ok(())).is_none());

        Ok(())
    }

    #[test]
    /// A successful storage read leaves the failed-write recovery obligation outstanding.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn successful_storage_read_cannot_claim_recovery_of_failed_write() -> Result<(), String> {
        use dashboard_configurator::editor::StorageFailure;
        let mut adapter = AdapterState::default();
        check!(
            adapter
                .storage(StorageArea::Draft, Err(StorageIssue::Failure(StorageFailure::Quota)))
                .is_some()
        );
        check!(adapter.storage_read(StorageArea::Draft, Ok(())).is_none());
        check!(adapter.storage(StorageArea::Draft, Ok(())).is_some());

        Ok(())
    }

    #[test]
    /// Forced conflict replacement reports its actual read/write failure, then emits recovery only after a successful
    /// save.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn draft_conflict_replacement_reports_actual_failure_then_one_recovery() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, SaveStatus, StorageFailure};
        for failure in [
            StorageFailure::Quota,
            StorageFailure::Denied,
            StorageFailure::Unavailable,
        ] {
            let mut editor = Editor::try_default().checked()?;
            let mut adapter = AdapterState::default();
            let mut events = EventStore::default();
            let mut console = CapturedConsole::default();
            let previous = Some("previous draft".to_owned());
            let current = Some("another tab's draft".to_owned());
            let request = editor.begin_save().checked()?;
            let mut wrote_conflict = false;
            let conflict = attempt_draft_save(false, Ok(current.clone()), &previous, || {
                wrote_conflict = true;
                Ok(())
            });
            check!(!wrote_conflict, "conflicting draft must not be written");
            check!(conflict.is_conflict());
            check!(conflict.storage_result().is_none()); // conflict has its own once-only hook
            check_eq!(
                editor
                    .acknowledge_save(request.token(), conflict.acknowledgment())
                    .err()
                    .checked()?,
                EditorError::Storage(StorageFailure::Denied)
            );
            let notice = adapter
                .storage(StorageArea::Draft, Err(StorageIssue::Conflict))
                .checked()?;
            let receipt = emit(&mut events, &mut console, true, notice.input(0, None)).checked()?;
            check!(events.get(receipt.seq).is_some());

            let failed_request = editor.begin_save().checked()?;
            let observation = if failure == StorageFailure::Unavailable {
                Err(failure)
            } else {
                Ok(current.clone())
            };
            let mut attempted = false;
            let failed = attempt_draft_save(true, observation, &previous, || {
                attempted = true;
                Err(failure)
            });
            check_eq!(
                attempted,
                failure != StorageFailure::Unavailable,
                "failed read must not write"
            );
            check!(!failed.is_conflict()); // the old conflict is not this operation's outcome
            check_eq!(
                editor
                    .acknowledge_save(failed_request.token(), failed.acknowledgment())
                    .err()
                    .checked()?,
                EditorError::Storage(failure)
            );
            check_eq!(editor.save_status(), SaveStatus::Failed(failure));
            let failure_notice = adapter
                .storage(StorageArea::Draft, failed.storage_result().checked()?)
                .checked()?;
            check_eq!(failure_notice.code, "storage.failed");
            let failure_receipt = emit(&mut events, &mut console, true, failure_notice.input(1, None)).checked()?;
            check!(events.get(failure_receipt.seq).is_some());
            check_eq!(events.snapshot(&EventFilter::new("recovered")).matching(), 0);
            check_eq!(console.0.len(), 2);

            let retry_request = editor.begin_save().checked()?;
            let saved = attempt_draft_save(true, Ok(current), &previous, || Ok(()));
            editor
                .acknowledge_save(retry_request.token(), saved.acknowledgment())
                .checked()?;
            check_eq!(editor.save_status(), SaveStatus::Saved);
            let recovery_notice = adapter
                .storage(StorageArea::Draft, saved.storage_result().checked()?)
                .checked()?;
            check_eq!(recovery_notice.code, "storage.recovered");
            let recovery_receipt = emit(&mut events, &mut console, true, recovery_notice.input(2, None)).checked()?;
            check!(events.get(recovery_receipt.seq).is_some());
            check!(
                adapter
                    .storage(StorageArea::Draft, saved.storage_result().checked()?)
                    .is_none()
            );
            let snapshot = events.snapshot(&EventFilter::default());
            check_eq!(snapshot.records().len(), 3);
            check!(snapshot.records().iter().all(|event| event.count.value == 1));
            check_eq!(events.snapshot(&EventFilter::new("recovered")).matching(), 1);
        }
        Ok(())
    }

    #[test]
    /// Preset reload failures and recovery use the read lane; successful reload cannot recover the independent failed
    /// write.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn preset_reload_reports_read_failure_and_recovery_without_recovering_failed_write() -> Result<(), String> {
        use dashboard_configurator::appearance_presets::{PresetError, PresetStatus, PresetStore};
        use dashboard_configurator::editor::StorageFailure;
        let saved = Some(r#"{"version":1,"records":[]}"#.to_owned());
        for failure in [
            StorageFailure::Denied,
            StorageFailure::Quota,
            StorageFailure::Unavailable,
        ] {
            let mut presets = PresetStore::restore(Ok(saved.clone()));
            check_eq!(presets.status(), PresetStatus::Saved);
            let mut adapter = AdapterState::default();
            let mut events = EventStore::default();
            let mut console = CapturedConsole::default();

            // A real failed write remains a separate recovery obligation.
            let write = presets.begin_save().checked()?;
            presets.finish_save(&write, Err(StorageFailure::Quota)).checked()?;
            check_eq!(presets.status(), PresetStatus::Failed(StorageFailure::Quota));
            let notice = adapter
                .storage(StorageArea::Presets, Err(StorageIssue::Failure(StorageFailure::Quota)))
                .checked()?;
            let receipt = emit(&mut events, &mut console, true, notice.input(0, None)).checked()?;
            check!(events.get(receipt.seq).is_some());

            let (result, read) = reload_preset_attempt(&mut presets, Err(failure));
            check_eq!(result, Err(PresetError::Storage(failure)));
            check_eq!(presets.status(), PresetStatus::Failed(failure));
            check!(matches!(presets.begin_save(), Err(PresetError::Conflict)));
            let read_notice = adapter.storage_read(StorageArea::Presets, read).checked()?;
            check_eq!(read_notice.code, "storage.failed");
            check!(read_notice.message.starts_with("Read:"));
            let read_receipt = emit(&mut events, &mut console, true, read_notice.input(1, None)).checked()?;
            check!(events.get(read_receipt.seq).is_some());

            let (reload_result, reload_read) = reload_preset_attempt(&mut presets, Ok(saved.clone()));
            check_eq!(reload_result, Ok(()));
            check_eq!(presets.status(), PresetStatus::Saved);
            let recovered_notice = adapter.storage_read(StorageArea::Presets, reload_read).checked()?;
            check_eq!(recovered_notice.code, "storage.recovered");
            check!(recovered_notice.message.starts_with("Read:"));
            let recovered_receipt = emit(&mut events, &mut console, true, recovered_notice.input(2, None)).checked()?;
            check!(events.get(recovered_receipt.seq).is_some());
            let (repeated_result, repeated_read) = reload_preset_attempt(&mut presets, Ok(saved.clone()));
            check_eq!(repeated_result, Ok(()));
            check!(adapter.storage_read(StorageArea::Presets, repeated_read).is_none());
            check_eq!(events.snapshot(&EventFilter::new("recovered")).matching(), 1);
            check_eq!(console.0.len(), 2);

            let save_request = presets.begin_save().checked()?;
            presets.finish_save(&save_request, Ok(())).checked()?;
            let write_notice = adapter.storage(StorageArea::Presets, Ok(())).checked()?;
            check!(write_notice.message.starts_with("Write:"));
            let write_receipt = emit(&mut events, &mut console, true, write_notice.input(3, None)).checked()?;
            check!(events.get(write_receipt.seq).is_some());
            check!(adapter.storage(StorageArea::Presets, Ok(())).is_none());
            let snapshot = events.snapshot(&EventFilter::default());
            check_eq!(snapshot.records().len(), 4);
            check!(snapshot.records().iter().all(|event| event.count.value == 1));
        }

        Ok(())
    }
    #[test]
    /// Input outcome changes emit bounded notices, and invalid inspection reports suppressed commands without
    /// dispatching them.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn synthetic_input_and_inspection_outcomes_are_bounded_quiet_and_distinct_from_dispatch() -> Result<(), String> {
        use dashboard_configurator::config::*;
        use dashboard_configurator::event_adapters::{SimulationObservation, simulation_changes};
        use dashboard_configurator::simulator::{ControlSimulator, SimulationInput};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let before = SimulationObservation::capture(&sim);
        check_eq!(sim.custom_input(Channel::Boost, "1.5"), InputOutcome::Accepted);
        let after = SimulationObservation::capture(&sim);
        check!(
            simulation_changes(&before, &after)
                .iter()
                .any(|n| n.code == "simulation.input")
        );
        let before_step = SimulationObservation::capture(&sim);
        check_eq!(sim.custom_input(Channel::Boost, "1.6"), InputOutcome::Accepted);
        check!(simulation_changes(&before_step, &SimulationObservation::capture(&sim)).is_empty());
        let before_update = SimulationObservation::capture(&sim);
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Boost,
                value: f32::NAN,
                at_ms: sim.now_ms() + 1,
            }),
            InputOutcome::Rejected(SampleError::InvalidValue)
        );
        check!(
            simulation_changes(&before_update, &SimulationObservation::capture(&sim))
                .iter()
                .any(|n| n.code == "simulation.input")
        );
        sim.inspect_invalid(sim.config().config().controls);
        let before_ack = SimulationObservation::capture(&sim);
        sim.acknowledge_warnings();
        let notices = simulation_changes(&before_ack, &SimulationObservation::capture(&sim));
        check_eq!(notices.len(), 1);
        check_eq!(notices.first().checked()?.code, "simulation.inspection");
        check!(notices.first().checked()?.message.contains("not dispatched"));
        check!(sim.pending_warning_command().is_none());

        Ok(())
    }
}
