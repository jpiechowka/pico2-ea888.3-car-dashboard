//! Protect private diagnostic output and default owner behavior at subsystem boundaries.

use crate::appearance_presets::{AppearanceSession, AppearanceSnapshot, AppearanceSource, PresetStore, SnapshotIssue};
use crate::budgets::ResourceCache;
use crate::build_flash::BuildSelection;
use crate::config::{ErrorCode, Field};
use crate::diagnostic_relay::Queue;
use crate::event_adapters::{ConsoleCapture, ConsoleSink as _, RenderIssue};
use crate::events::{Category, EventFilter, EventInput, EventSink as _, EventStore, Severity};
use crate::fixture_checks::{Checked as _, check, check_eq};
use crate::frame_callbacks::FrameCallbacks;
use crate::helper_client::{ArtifactDisplayCache, PreparedBuild};
use crate::navigation::Workspace;
use crate::playback::{CallbackGate, ControlSimulator};
use crate::rendering::Preview;
use crate::timing::{TraceCapture, TraceStatus};
use crate::transactions::{Editor, EditorError, RawField};

/// Verify a fresh preset session, the precision diagnostic and redaction of custom names.
///
/// # Errors
/// Returns a fixture error or an unexpected initial choice, field location or diagnostic.
#[test]
fn preset_diagnostics_keep_names_private() -> Result<(), String> {
    let editor = Editor::try_default().checked()?;
    let session = AppearanceSession::default();
    check_eq!(session.source(), AppearanceSource::Selected);
    check_eq!(session.palette(), None);
    let mut store = PresetStore::restore(Ok(None));
    let style = AppearanceSnapshot::from_widget(editor.preview().config().widgets.first().checked()?);
    store.add("Private tuning", style).checked()?;
    let label = format!("{store:?}");
    check!(label.contains("records_count: 1"));
    check!(!label.contains("Private tuning"));
    let issue = EditorError::from(SnapshotIssue::Precision);
    check!(
        matches!(issue,EditorError::Validation(error) if error.code==ErrorCode::Bounds && error.field==Field::Decimals && error.widget.is_none())
    );
    Ok(())
}

/// Verify stock options and distinguish populated caches without printing project data.
///
/// # Errors
/// Returns a setup failure, incorrect clock or inconsistent cache and build metadata.
#[test]
fn build_diagnostics_track_cached_content() -> Result<(), String> {
    let editor = Editor::try_default().checked()?;
    let selection = BuildSelection::default();
    check!(!selection.custom);
    check_eq!(selection.cpu.text(), "150000000");
    check_eq!(selection.spi.text(), "37500000");
    let stock = selection.normalized().checked()?;
    check_eq!(stock.clock.actual_cpu_hz, 150_000_000);
    check_eq!(stock.clock.actual_spi_hz, 37_500_000);
    let mut resources = ResourceCache::default();
    let mut artifacts = ArtifactDisplayCache::default();
    check!(format!("{resources:?}").contains("has_accepted: false"));
    check!(format!("{artifacts:?}").contains("has_content: false"));
    check!(resources.inspect(&editor).checked()?.accepted.is_some());
    check!(artifacts.inspect(&editor, &selection).is_ok());
    check!(format!("{resources:?}").contains("has_accepted: true"));
    check!(format!("{artifacts:?}").contains("has_content: true"));
    let prepared = PreparedBuild::capture(&editor, &selection, 7).checked()?;
    let label = format!("{prepared:?}");
    check!(label.contains("options_revision: 7"));
    check!(label.contains(&format!("bytes_bytes: {}", prepared.bytes().len())));
    check!(!label.contains("project_sha256"));
    Ok(())
}

/// Returns success when warning storage, filtering and relay accounting keep private text out of Debug output.
///
/// # Errors
/// Reports failed admission, unexpected counters, a stale lease or disclosure of user data.
#[test]
fn event_metadata_omits_private_text() -> Result<(), String> {
    let message = "Private event";
    let input = EventInput {
        category: Category::Storage,
        severity: Severity::Warn,
        code: "storage.failed",
        subject: Some("Private subject"),
        message,
        elapsed_ms: 7,
        wall_clock_ms: None,
    };
    let label = format!("{input:?}");
    check!(label.contains("elapsed_ms: 7"));
    check!(!label.contains("Private"));
    let mut store = EventStore::default();
    let filter = EventFilter::new(message);
    let receipt = store.record(input).checked()?;
    let snapshot = store.snapshot(&EventFilter::default());
    check_eq!(snapshot.records().len(), 1);
    check_eq!(snapshot.newest(), Some(receipt.seq));
    check_eq!(store.snapshot(&filter).matching(), 1);
    let mut queue = Queue::default();
    check!(queue.synchronize(Some(1), true));
    queue.offer(store.get(receipt.seq).checked()?, 9, Workspace::Views, 0);
    check_eq!(queue.queued(), 1);
    let (lease, body) = queue.begin().checked()?;
    check!(!body.is_empty());
    for (metadata, expected) in [
        (format!("{filter:?}"), "query_bytes: 13"),
        (format!("{snapshot:?}"), "records_count: 1"),
        (format!("{store:?}"), "records_count: 1"),
        (format!("{queue:?}"), "has_inflight: true"),
    ] {
        check!(metadata.contains(expected));
        check!(!metadata.contains("Private"));
    }
    check!(queue.settle(lease, None));
    check_eq!(queue.dropped(), 1);
    Ok(())
}

/// Returns success when capture preserves UTF-8 boundaries, counts replacements and reports canvas failures.
///
/// # Errors
/// Reports unexpected captured bytes, replacement loss, exposed console text or an incorrect canvas diagnostic.
#[test]
fn console_capture_keeps_utf8_boundaries() -> Result<(), String> {
    let mut sink = ConsoleCapture::<7>::default();
    sink.write(Severity::Warn, "secret\u{e9}");
    check_eq!(sink.latest(), Some((Severity::Warn, "secret", true)));
    let metadata = format!("{sink:?}");
    check!(metadata.contains("truncated: true"));
    check!(!metadata.contains("secret"));
    sink.write(Severity::Info, "ok");
    check_eq!(sink.latest(), Some((Severity::Info, "ok", false)));
    check_eq!(sink.replaced().value, 1);
    check_eq!(RenderIssue::CanvasContext.to_string(), "Canvas context unavailable");
    Ok(())
}

/// Verify default preview state, callback retirement and invalid draft redaction.
///
/// # Errors
/// Returns a setup error, accepted stale callback or an inconsistent diagnostic.
#[test]
fn preview_defaults_isolate_invalid_drafts() -> Result<(), String> {
    let mut editor = Editor::try_default().checked()?;
    let preview = Preview::default();
    check!(preview.snapshot().is_none());
    check!(format!("{preview:?}").contains("has_pending: false"));
    let simulator = ControlSimulator::new(editor.preview().clone());
    check!(format!("{simulator:?}").contains("invalid: false"));
    let source = simulator.source_key();
    let mut gate = CallbackGate::default();
    let token = gate.capture(source).checked()?;
    check!(gate.is_current(token, source));
    gate.retire();
    check!(!gate.is_current(token, source));
    let mut callbacks = FrameCallbacks::<u8>::default();
    check!(!callbacks.has_completion());
    let request = callbacks.queue_appearance().checked()?;
    check!(callbacks.finish_appearance(request));
    let mut trace = TraceCapture::default();
    check_eq!(trace.status(), TraceStatus::Stopped);
    trace.start(10.0).checked()?;
    check_eq!(trace.status(), TraceStatus::Recording);
    trace.stop(11.0).checked()?;
    let revision = editor
        .set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "secret".into())
        .checked()?;
    check_eq!(revision, editor.revision());
    let draft = editor.diagnostic().checked()?;
    let metadata = format!("{draft:?}");
    check!(metadata.contains("raw_count: 1"));
    check!(!metadata.contains("secret"));
    check!(editor.export_binary().is_err());
    Ok(())
}
