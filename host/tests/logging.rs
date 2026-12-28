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
//! Bounded log retention, loss accounting, UTF-8 truncation and coherent page snapshots.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check UTF-8, concurrent sequence accounting and sticky fault retention.
    use core::fmt::Write as _;
    use std::thread;

    use dashboard_host_validation::logging::{Entry, LOG_ENTRIES, Level, LogBuffer, LogStore, Message, VISIBLE_LINES};
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns an Info fixture whose timestamp is `n` milliseconds and message embeds the same number.
    fn entry(n: u64) -> Entry { Entry::new(Level::Info, n, format_args!("record {n}")) }

    /// Quality logging emits transitions only and preserves the dedicated latest-fault record through
    /// recovery/staleness.
    ///
    /// # Errors
    /// Returns an error on a repeated quality log or missing state transition.
    #[test]
    fn qualified_quality_logs_only_changes_and_preserves_latest_fault() -> Result<(), String> {
        use dashboard_core::acquisition::AcquisitionModel;
        use dashboard_core::logging::QualityTransitions;
        use dashboard_core::samples::{Quality, SensorId};
        let logs = LogStore::<CriticalSectionRawMutex>::new();
        let mut model = AcquisitionModel::demo();
        let mut transitions = QualityTransitions::new();
        transitions.log(&logs, &model.snapshot(), 0);
        check!(logs.window(None).checked()?.entries.is_empty());
        check!(model.ingest_batch([1., 90., 95., 80., 30., 700., 13.8, 1.], 1));
        transitions.log(&logs, &model.snapshot(), 1);
        let first = logs.window(None).checked()?.newest;
        transitions.log(&logs, &model.snapshot(), 2);
        check_eq!(logs.window(None).checked()?.newest, first);
        logs.push(Level::Fault, 3, format_args!("transport fault"));
        check!(model.mark_fault(SensorId::Oil, Quality::TransportError, 4));
        transitions.log(&logs, &model.snapshot(), 4);
        let window = logs.window(None).checked()?;
        check!(window.entries.last().checked()?.entry.message.as_str().contains("OIL"));
        check_eq!(logs.fault().checked()?.message.as_str(), "transport fault");
        transitions.log(&logs, &model.snapshot(), 10000);
        check!(
            logs.window(None)
                .checked()?
                .entries
                .iter()
                .any(|event| event.entry.message.as_str().contains("STALE"))
        );
        check!(model.ingest_batch([1., 90., 95., 80., 30., 700., 13.8, 1.], 10001));
        transitions.log(&logs, &model.snapshot(), 10001);
        let newest = logs.window(None).checked()?.newest;
        transitions.log(&logs, &model.snapshot(), 10002);
        check_eq!(logs.window(None).checked()?.newest, newest);
        Ok(())
    }

    /// Forty-byte truncation preserves a UTF-8 prefix and makes later formatting attempts fail consistently.
    ///
    /// # Panics
    /// Fails if truncation splits a UTF-8 character or loses its marker.
    #[test]
    fn message_truncation_preserves_a_utf8_prefix_and_reports_format_failure() {
        for input in [
            "a".repeat(40),
            "a".repeat(41),
            "\u{1F980}".repeat(11),
            format!("{}\u{1F980}z", "a".repeat(38)),
        ] {
            let entry = Entry::new(Level::Info, u64::MAX, format_args!("{input}"));
            assert!(input.starts_with(entry.message.as_str()));
            assert!(entry.message.as_str().len() <= 40);
            assert_eq!(entry.message.truncated(), input.len() > 40);
            assert_eq!(entry.timestamp_ms, u64::MAX);
        }
        let mut message = Message::new();
        assert!(write!(message, "{}", "b".repeat(41)).is_err());
        assert!(write!(message, "x").is_err());
        assert_eq!(message.as_str(), "b".repeat(40));
    }

    /// Sequence-based scroll anchors survive insertions and clamp to retained history after eviction.
    ///
    /// # Errors
    /// Returns an error on a sequence anchor that drifts after a full-ring insertion.
    #[test]
    fn sequence_anchor_survives_full_ring_insertions_and_clamps_after_eviction() -> Result<(), String> {
        let mut ring = LogBuffer::new();
        check!(ring.window(None).entries.is_empty());
        check_eq!(ring.scroll(None, i32::MIN), None);
        for n in 1..=u64::try_from(LOG_ENTRIES).checked()? {
            check!(ring.push(entry(n)));
        }
        let anchor = ring.scroll(None, -20);
        let old = ring.window(anchor);
        check_eq!(old.entries.len(), VISIBLE_LINES);
        check_eq!(old.entries.last().checked()?.sequence, 108);
        for n in 129..=135 {
            check!(ring.push(entry(n)));
        }
        let stable = ring.window(anchor);
        check_eq!(old.entries, stable.entries);
        check_eq!(stable.overwritten, 7);
        check_eq!(ring.scroll(anchor, i32::MAX), None);
        let oldest = ring.scroll(None, i32::MIN);
        check_eq!(ring.window(oldest).entries.first().checked()?.sequence, 8);
        for n in 136..=300 {
            check!(ring.push(entry(n)));
        }
        let clamped = ring.window(anchor);
        check_eq!(clamped.entries.first().checked()?.sequence, 173);
        check_eq!(
            clamped.entries.last().checked()?.sequence,
            173 + u64::try_from(VISIBLE_LINES).checked()? - 1
        );
        check_eq!(clamped.overwritten, 172);
        Ok(())
    }

    /// Informational floods cannot erase the dedicated fault; truncation, overwrite and replacement counters account
    /// for loss.
    ///
    /// # Errors
    /// Returns an error on a protected fault overwritten by informational events.
    #[test]
    fn fault_record_survives_informational_floods_and_counters_account_for_loss() -> Result<(), String> {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        store.push(Level::Fault, 1, format_args!("critical condition"));
        for n in 0..400 {
            store.push(Level::Info, n, format_args!("{}", "a".repeat(41)));
        }
        let fault = store.fault().checked()?;
        check_eq!(fault.message.as_str(), "critical condition");
        let window = store.window(None).checked()?;
        check_eq!(window.newest, Some(401));
        check_eq!(window.overwritten, 401 - u64::try_from(LOG_ENTRIES).checked()?);
        let counters = store.counters();
        check_eq!(counters.truncated, 400);
        check_eq!(counters.contention, 0);
        store.push(Level::Fault, 1000, format_args!("new failure"));
        check_eq!(store.fault().checked()?.timestamp_ms, 1000);
        check_eq!(store.counters().fault_replacements, 1);
        Ok(())
    }

    /// Two producers account for all 10,000 attempts as accepted sequence entries or contention drops.
    ///
    /// # Errors
    /// Returns an error on an unaccounted producer attempt or inconsistent retained ordering.
    #[test]
    fn simultaneous_producers_account_for_every_attempt_without_waiting_for_history() -> Result<(), String> {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        thread::scope(|scope| {
            let writers = [0_i32, 1_i32].map(|core| {
                let shared = &store;
                scope.spawn(move || {
                    for n in 0..5000 {
                        shared.push(Level::Info, n, format_args!("core {core} n {n}"));
                    }
                })
            });
            for writer in writers {
                writer
                    .join()
                    .map_err(|cause| format!("log writer panicked: {cause:?}"))?;
            }
            Ok::<(), String>(())
        })?;
        let window = store.window(None).checked()?;
        let counters = store.counters();
        check_eq!(window.newest.checked()? + u64::from(counters.contention), 10_000);
        check_eq!(counters.exhausted, 0);
        check_eq!(window.entries.len(), VISIBLE_LINES);
        for pair in window.entries.array_windows::<2>() {
            check_eq!(pair[1].sequence, pair[0].sequence + 1);
        }
        Ok(())
    }

    /// Control characters render exactly as question marks, preventing text from escaping its row.
    ///
    /// # Panics
    /// Fails if a control character escapes the display row.
    #[test]
    fn control_characters_cannot_draw_outside_their_log_row() {
        use dashboard_host_validation::AlignedFrame;
        use dashboard_host_validation::logging_view::LogPage;
        use dashboard_host_validation::renderer::St7789Renderer;
        let store = LogStore::<CriticalSectionRawMutex>::new();
        let safe = LogStore::<CriticalSectionRawMutex>::new();
        store.push(Level::Info, 123, format_args!("A\nB\rC\tD"));
        safe.push(Level::Info, 123, format_args!("A?B?C?D"));
        let mut actual = AlignedFrame::boxed();
        let mut expected = AlignedFrame::boxed();
        LogPage::capture(&store, None).draw_full(&mut St7789Renderer::new(&mut actual.0));
        LogPage::capture(&safe, None).draw_full(&mut St7789Renderer::new(&mut expected.0));
        assert_eq!(actual.0.as_slice(), expected.0.as_slice());
    }

    /// Captured pages remain coherent while the ring wraps between row draws and clear both reused framebuffers.
    ///
    /// # Panics
    /// Fails if concurrent writes change an already captured page.
    #[test]
    fn captured_page_is_stable_during_production_and_clears_both_framebuffers() {
        use dashboard_host_validation::AlignedFrame;
        use dashboard_host_validation::logging_view::LogPage;
        use dashboard_host_validation::renderer::St7789Renderer;
        let store = LogStore::<CriticalSectionRawMutex>::new();
        store.push(Level::Fault, u64::MAX, format_args!("explicit failure"));
        for n in 0..128 {
            store.push(Level::Info, n, format_args!("0123456789012345678901234567890123456789"));
        }
        let page = LogPage::capture(&store, None);
        let mut reference = AlignedFrame::boxed();
        page.draw_full(&mut St7789Renderer::new(&mut reference.0));
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        for frame in &mut frames {
            frame.0.fill(0xCC);
            let mut display = St7789Renderer::new(&mut frame.0);
            page.draw_header(&mut display);
            for row in 0..=VISIBLE_LINES {
                // Models an await between rows: no retained storage guard and no
                // accidental mixture of snapshots even while the ring wraps.
                for n in 0..30 {
                    store.push(Level::Info, n, format_args!("new"));
                }
                page.draw_row(&mut display, row);
            }
            page.draw_footer(&mut display);
            assert_eq!(frame.0.as_slice(), reference.0.as_slice());
        }
        let new_page = LogPage::capture(&store, None);
        let mut new_reference = AlignedFrame::boxed();
        new_page.draw_full(&mut St7789Renderer::new(&mut new_reference.0));
        let header = 16 * 320 * 2..31 * 320 * 2;
        assert_eq!(reference.0.get(header.clone()), new_reference.0.get(header.clone()));
        assert!(reference.0.get(header).is_some(), "header must be in bounds");
        for frame in &mut frames {
            new_page.draw_full(&mut St7789Renderer::new(&mut frame.0));
            assert_eq!(frame.0.as_slice(), new_reference.0.as_slice());
        }
        // An invalid row index is inert, including usize::MAX.
        new_page.draw_row(&mut St7789Renderer::new(&mut frames[0].0), usize::MAX);
        assert_eq!(frames[0].0.as_slice(), new_reference.0.as_slice());
    }
}
