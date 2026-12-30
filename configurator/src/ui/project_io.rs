//! Atomic complete-project persistence. One current IDB record, one writer per UI.
use alloc::rc::Rc;
use core::cell::Cell;

use dashboard_config_tools::project::{ExportMode, MAX_PROJECT_BYTES, Project};
#[cfg(feature = "browser-tests")]
use dashboard_configurator::editor::SaveRequest;
use js_sys::Reflect;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;

use super::feedback::{self, Availability};
use super::idb::{CURRENT, PROJECTS as STORE, database, request, settled};
use super::{
    AnyView,
    Category,
    Editor,
    EditorError,
    Get as _,
    GetUntracked as _,
    JsCast as _,
    MAX_SAVED_BYTES,
    Notice,
    RwSignal,
    SaveStatus,
    SaveToken,
    Set as _,
    StorageArea,
    StorageFailure,
    StorageIssue,
    Ui,
    Update as _,
    WithUntracked as _,
    browser_warning,
    error_text,
    idb,
    io,
    originals,
};
/// Per-UI restore/save serialization and optimistic stored-record conflict state.
#[derive(Clone, Copy)]
pub(super) struct State {
    /// Initial restore finished, including unavailable/corrupt outcomes; saves may now start.
    ready: RwSignal<bool>,
    /// This UI currently owns one restore/save operation.
    busy: RwSignal<bool>,
    /// Active download mode, shared between both panels.
    exporting: RwSignal<Option<ExportMode>>,
    /// Coalesced request to retry saving after readiness/current work completes.
    pending: RwSignal<bool>,
    /// Last observed or successfully written envelope; absent means no known prior record.
    base: RwSignal<Option<String>>,
}
impl State {
    /// Return whether initial storage inspection has completed, without subscribing.
    pub(super) fn ready(self) -> bool { self.ready.get_untracked() }

    /// Return whether browser restore may still replace the editor.
    pub(super) fn restoring(self) -> bool { !self.ready.get() }

    /// Return whether a file operation would contend for original artwork bytes.
    pub(super) fn materializing(self) -> bool { self.restoring() || self.exporting.get().is_some() }

    /// Returns unready, idle storage state with no queued save or expected stored envelope.
    pub(super) fn new() -> Self {
        Self {
            ready: RwSignal::new(false),
            busy: RwSignal::new(false),
            exporting: RwSignal::new(None),
            pending: RwSignal::new(false),
            base: RwSignal::new(None),
        }
    }
}
/// Return the manual save control for `handles`. An explicit conflict override never queues.
pub(super) fn save_button(handles: &Ui) -> AnyView {
    let ui = *handles;
    feedback::button(
        "save-project",
        || "Save here",
        "Saving\u{2026}",
        move || {
            if ui.project_store.busy.get() && !ui.project_store.restoring() {
                Availability::Busy
            } else {
                Availability::idle(ui.snapshot_blocked())
            }
        },
        move || save(&ui, true),
    )
}

/// Return the shared project export control for `handles`, `mode` and idle `label`.
/// Only the active mode reports work. Independent actions can still inspect or edit the project.
pub(super) fn export_button(
    handles: &Ui,
    mode: ExportMode,
    label: &'static str,
) -> AnyView {
    let ui = *handles;
    let state = ui.project_store;
    feedback::button(
        if mode == ExportMode::Complete {
            "primary project-export"
        } else {
            "project-export"
        },
        move || label,
        "Preparing file\u{2026}",
        move || {
            if state.exporting.get() == Some(mode) {
                Availability::Busy
            } else {
                Availability::idle(ui.snapshot_blocked() || state.materializing() || io::Download::Project.recent(&ui))
            }
        },
        move || export(&ui, mode),
    )
}

/// Returns `record`'s bounded envelope string, or `None` only for an undefined record.
///
/// Reflection, wrong types, conversion and byte-bound failures return JS errors; checks JS code-unit length
/// before allocating Rust text, then enforces `MAX_SAVED_BYTES` UTF-8.
///
/// # Errors
/// Reject malformed records, conversion failures and envelopes exceeding the byte limit.
fn envelope(record: &JsValue) -> Result<Option<String>, JsValue> {
    if record.is_undefined() {
        return Ok(None);
    }
    let value = Reflect::get(record, &"envelope".into())?;
    if !value.is_string() {
        return Err(JsValue::NULL);
    }
    let js: js_sys::JsString = value.unchecked_into();
    if usize::try_from(js.length()).map_err(|_overflow| JsValue::NULL)? > MAX_SAVED_BYTES {
        return Err(JsValue::NULL);
    }
    let text = js.as_string().ok_or(JsValue::NULL)?;
    if text.len() > MAX_SAVED_BYTES {
        return Err(JsValue::NULL);
    }
    Ok(Some(text))
}
/// Starts initial complete-project restore for `handles` under the origin lock and one materialization
/// lease.
///
/// Publishes only if the captured editor stamp is unchanged and ready. Corrupt or late records and owner
/// exhaustion retain the current editor and block queued replacement. Exhaustion requests a reload without
/// blaming stored data. Storage failure reports unavailability, marks initialization ready and may service a
/// queued save. Disposed UI suppresses completion; persistent bytes are never repaired here.
pub(super) fn restore(handles: &Ui) {
    let ui = *handles;
    let stamp = ui.editor.with_untracked(Editor::stamp);
    ui.project_store.busy.set(true);
    spawn_local(async move {
        let result = originals::locked(async {
            let _lease = originals::Materialization::acquire()?;
            let db = database().await?;
            let outcome = async {
                let tx = db.transaction_with_str(STORE)?;
                let get = tx.object_store(STORE)?.get(&CURRENT.into())?;
                request(&get).await
            }
            .await;
            db.close();
            let record = outcome?;
            let decoded = async {
                let text = envelope(&record).ok().flatten()?;
                let value = Reflect::get(&record, &"project".into()).ok()?;
                let array = value.dyn_into::<js_sys::Uint8Array>().ok()?;
                if usize::try_from(array.length()).ok()? > MAX_PROJECT_BYTES {
                    return None;
                }
                let project = Project::decode(&array.to_vec()).ok()?;
                let restored = originals::restore_locked(project, &record).await.ok()?;
                Some(Editor::from_prepared_project_saved(restored, &text))
            }
            .await;
            Ok((record, decoded))
        })
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        let mut conflict = false;
        if let Ok((record, decoded)) = result {
            match envelope(&record) {
                Ok(Some(text)) => {
                    ui.project_store.base.set(Some(text.clone()));
                    match decoded {
                        Some(Ok(editor))
                            if ui.editor.with_untracked(|current_editor| {
                                current_editor.stamp() == stamp && current_editor.action_readiness().block.is_none()
                            }) =>
                        {
                            ui.editor.set(editor);
                            ui.saved_bytes.set(Some(text));
                            ui.notice.success("Project restored from this browser.".into());
                        }
                        Some(Ok(_)) => {
                            conflict = true;
                            ui.notice.error(
                                "A saved project is available, but you already started editing. Current edits were \
                                 kept; Save here explicitly replaces the stored project."
                                    .into(),
                            );
                        }
                        Some(Err(EditorError::CounterExhausted)) => {
                            conflict = true;
                            ui.notice.error(
                                "Studio ran out of editor identities. Export current edits and reload to restore the \
                                 saved project."
                                    .into(),
                            );
                        }
                        Some(Err(_)) | None => {
                            conflict = true;
                            ui.notice.error(
                                "Saved complete project is invalid. Current document and stored bytes were kept; \
                                 import a backup or explicitly Save here."
                                    .into(),
                            );
                        }
                    }
                }
                Ok(None) => (),
                Err(_) => {
                    conflict = true;
                    ui.notice
                        .set("Stored project metadata is invalid. Current document was kept.".into());
                }
            }
        } else {
            ui.notice.error(
                "Complete-project browser storage is unavailable or busy. Close older Studio tabs and retry Save; \
                 export .eavp to keep your work."
                    .into(),
            );
            ui.storage_read_outcome(
                StorageArea::Draft,
                Err(StorageIssue::Failure(StorageFailure::Unavailable)),
            );
        }
        ui.conflict.set(conflict);
        ui.project_store.ready.set(true);
        ui.project_store.busy.set(false);
        if ui.project_store.pending.get_untracked() && !conflict {
            save(&ui, false);
        }
    });
}
/// Classified optimistic write result; only Written acknowledges native transaction completion.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteOutcome {
    /// Record put was queued and transaction completion acknowledged.
    Written,
    /// Captured editor save authority was stale when the prior record arrived.
    Stale,
    /// Prior stored envelope differed from the expected base without replacement authority.
    Conflict,
    /// Put/settlement failed or no successful callback outcome was observed.
    Failed,
}
/// Writes `record` through `db` for current `handles` save `token`.
///
/// Within one readwrite transaction, compares the prior envelope to `base` unless `replace` is explicit.
/// Returns classified stale/conflict/failed outcomes; transaction/store/request creation errors return JS
/// errors. Only complete upgrades queued put to acknowledged Written. Cancellation attempts abort through
/// settlement ownership; failure need not prove rollback.
///
/// # Errors
/// Propagate transaction, store and request creation errors separately from classified outcomes.
// CLIPPY-LOCAL W021 — Project publication waits on this tab's IndexedDB transaction.
#[expect(
    clippy::future_not_send,
    reason = "Project publication waits on this tab's IndexedDB transaction"
)]
async fn write(
    db: &web_sys::IdbDatabase,
    handles: &Ui,
    token: SaveToken,
    base: Option<String>,
    replace: bool,
    record: JsValue,
) -> Result<WriteOutcome, JsValue> {
    let ui = *handles;
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    let store = tx.object_store(STORE)?;
    let get = store.get(&CURRENT.into())?;
    let outcome = Rc::new(Cell::new(WriteOutcome::Failed));
    let result = Rc::clone(&outcome);
    let put_store = store.clone();
    let transaction = tx.clone();
    let observed = get.clone();
    let read = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        if ui.editor.try_with_untracked(|editor| editor.save_is_current(token)) != Some(true) {
            result.set(WriteOutcome::Stale);
            if transaction.abort().is_err() {
                browser_warning("Browser transaction abort unavailable");
            }
            return;
        }
        let previous = observed.result().and_then(|envelope_record| envelope(&envelope_record));
        if !replace && previous.as_ref().ok() != Some(&base) {
            result.set(WriteOutcome::Conflict);
            if transaction.abort().is_err() {
                browser_warning("Browser transaction abort unavailable");
            }
            return;
        }
        match put_store.put_with_key(&record, &CURRENT.into()) {
            Ok(_) => result.set(WriteOutcome::Written),
            Err(_) => {
                if transaction.abort().is_err() {
                    browser_warning("Browser transaction abort unavailable");
                }
            }
        }
    });
    let _read = idb::SuccessHandler::new(get, read);
    let completed = settled(&tx).await;
    if completed.is_err() && outcome.get() == WriteOutcome::Written {
        outcome.set(WriteOutcome::Failed);
    }
    Ok(outcome.get())
}
/// Acknowledge a browser write `result` to `ui` for the original `token`.
///
/// Stale completions can update the saved revision without changing the current
/// editor. A reported storage failure is returned by the reducer and described
/// separately by the caller.
fn acknowledge_write(
    ui: &Ui,
    token: SaveToken,
    result: Result<(), StorageFailure>,
) {
    if let Some(Err(error)) = ui.editor.try_update(|editor| editor.acknowledge_save(token, result))
        && error != EditorError::StaleToken
        && !matches!(error,EditorError::Storage(failure) if result==Err(failure))
    {
        browser_warning("The editor could not acknowledge the completed project write");
    }
}

/// Captures and asynchronously saves `handles`' admitted project; `replace` explicitly bypasses the
/// stored-envelope conflict check.
///
/// Busy/unready automatic calls coalesce. A busy manual request cannot authorize any future write. Keeps
/// immutable source references pinned through transaction completion and acknowledges only the captured
/// token. Failure retains current/stored work as observed and requests export/reload; completion may queue
/// the newest save unless a cross-tab conflict blocks it.
pub(super) fn save(
    handles: &Ui,
    replace: bool,
) {
    let ui = *handles;
    let state = ui.project_store;
    if !state.ready.get_untracked() || state.busy.get_untracked() {
        if !replace {
            state.pending.set(true);
        }
        return;
    }
    if ui.conflict.get_untracked() && !replace {
        return;
    }
    state.pending.set(false);
    let Some(prepared) = ui.editor.try_update(Editor::begin_save) else {
        return;
    };
    let snapshot = match prepared {
        Ok(value) => value,
        Err(error) => {
            if replace || !ui.snapshot_blocked() {
                ui.notice.error(error_text(error));
            }
            return;
        }
    };
    let token = snapshot.token();
    let text = snapshot.json().to_owned();
    let base = state.base.get_untracked();
    state.busy.set(true);
    spawn_local(async move {
        let result = async {
            let bytes = snapshot
                .project()
                .encode(ExportMode::ConvertedOnly)
                .map_err(originals::project_failure)?;
            let record = js_sys::Object::new();
            if !Reflect::set(&record, &"envelope".into(), &text.clone().into())? {
                return Err("Browser rejected property assignment".into());
            }
            if !Reflect::set(&record, &"project".into(), &js_sys::Uint8Array::from(bytes.as_slice()))? {
                return Err("Browser rejected property assignment".into());
            }
            if let Some(reference) = snapshot
                .project()
                .artwork()
                .and_then(|action| action.original_reference())
                && !Reflect::set(&record, &"original".into(), &reference.key().into())?
            {
                return Err("Browser rejected property assignment".into());
            }
            originals::locked(async move {
                let db = database().await?;
                let result = write(&db, &ui, token, base, replace, record.into()).await;
                db.close();
                // Release original artwork pins only after the transaction settles.
                drop(snapshot);
                result
            })
            .await
        }
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        finish_save(&ui, result.unwrap_or(WriteOutcome::Failed), token, text, replace);
        state.busy.set(false);
        if state.pending.get_untracked() && !ui.conflict.get_untracked() {
            save(&ui, false);
        }
    });
}

/// Apply one completed write `result` for `token` to `ui`. Only a confirmed commit
/// publishes `text` as the stored base. `replace` indicates an explicit Save here operation.
fn finish_save(
    ui: &Ui,
    result: WriteOutcome,
    token: SaveToken,
    text: String,
    replace: bool,
) {
    let state = ui.project_store;
    match result {
        WriteOutcome::Written => {
            state.base.set(Some(text.clone()));
            ui.saved_bytes.set(Some(text));
            ui.conflict.set(false);
            acknowledge_write(ui, token, Ok(()));
            ui.storage_outcome(StorageArea::Draft, Ok(()));
            if replace && ui.editor.with_untracked(Editor::save_status) == SaveStatus::Saved {
                ui.notice.success("Project saved in this browser.".into());
            }
        }
        WriteOutcome::Stale => {
            if ui.editor.try_update(|editor| editor.retire_unwritten_save(token)) == Some(true) && replace {
                ui.notice
                    .set("Save interrupted by another edit. Review the project and save again.".into());
            }
        }
        WriteOutcome::Conflict => {
            ui.conflict.set(true);
            acknowledge_write(ui, token, Err(StorageFailure::Unavailable));
            ui.notice.error(
                "Another tab changed the stored project. Export your edits or use Save here to replace that record."
                    .into(),
            );
            ui.storage_outcome(StorageArea::Draft, Err(StorageIssue::Conflict));
        }
        WriteOutcome::Failed => {
            acknowledge_write(ui, token, Err(StorageFailure::Unavailable));
            ui.notice.error(
                "Complete project save could not be confirmed. Export .eavp first, close older Studio tabs, then \
                 reload before replacing stored work. Export preserves startup and original artwork."
                    .into(),
            );
            ui.storage_outcome(
                StorageArea::Draft,
                Err(StorageIssue::Failure(StorageFailure::Unavailable)),
            );
        }
    }
}

/// Captures `handles`' accepted project and requests a download using `mode`.
///
/// Complete mode materializes/verifies retained originals under a single materialization lease;
/// converted-only mode excludes originals without removing them from Studio. Later edits do not change the
/// captured export. Admission, source and download failures show notices; a started browser download is not
/// proof the user saved the file.
fn export(
    handles: &Ui,
    mode: ExportMode,
) {
    let ui = *handles;
    let state = ui.project_store;
    if !state.ready()
        || state.exporting.get_untracked().is_some()
        || super::untrack_with_diagnostics(|| io::Download::Project.recent(&ui))
    {
        return;
    }
    let project = match ui.editor.with_untracked(Editor::accepted_project) {
        Ok(project) => project,
        Err(failure) => {
            ui.notice.error(error_text(failure));
            return;
        }
    };
    let Ok(lease) = originals::Materialization::acquire() else {
        ui.notice
            .set("Another original-artwork operation is running. Try again when it finishes.".into());
        return;
    };
    state.exporting.set(Some(mode));
    spawn_local(async move {
        let result = async {
            let exportable = if mode == ExportMode::Complete {
                originals::materialize(project).await?
            } else {
                project
            };
            exportable.encode(mode).map_err(originals::project_failure)
        }
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        drop(lease);
        state.exporting.set(None);
        match result {
            Ok(bytes) => {
                match io::download(
                    &ui,
                    io::Download::Project,
                    if mode == ExportMode::Complete {
                        "dashboard.eavp"
                    } else {
                        "dashboard-converted.eavp"
                    },
                    "application/octet-stream",
                    &bytes,
                ) {
                    Ok(()) => {
                        ui.event(&Notice::info(
                            Category::ImportExport,
                            "project.exported",
                            Some("Project"),
                            format!("Project download started: {} bytes", bytes.len()),
                        ));
                        ui.notice.success(
                            if mode == ExportMode::Complete {
                                "Complete project download started; available original artwork is included."
                            } else {
                                "Smaller project download started. Current original artwork was retained in Studio."
                            }
                            .into(),
                        );
                    }
                    Err(_) => {
                        ui.notice
                            .error("Project download could not start. Check browser download permissions.".into());
                    }
                }
            }
            Err(_) => {
                ui.notice.error(
                    "Original artwork could not be loaded or verified. Complete export was not created; your current \
                     project is unchanged."
                        .into(),
                );
            }
        }
    });
}

#[cfg(feature = "browser-tests")]
/// Returns success after real-IDB stale-token/conflict/quota/late-restore regressions against `ui`; JS and
/// fixture failures return errors.
///
/// Mutates the current project record and temporarily replaces native put; isolated test origin only.
///
/// # Errors
/// Return storage, setup and fixture failures.
///
/// # Panics
/// Asserts that the racing view-name edit publishes its reported revision.
// CLIPPY-LOCAL W022 — The quota fixture retains a JS callback while the IndexedDB write settles.
#[expect(
    clippy::future_not_send,
    reason = "The quota fixture retains a JS callback while the IndexedDB write settles"
)]
pub(super) async fn browser_cases(ui: &Ui) -> Result<(), JsValue> {
    use super::browser_tests::{self, tick, until};
    let db = database().await?;
    let record = js_sys::Object::new();
    if !Reflect::set(&record, &"envelope".into(), &"external-writer".into())? {
        return Err("Browser rejected property assignment".into());
    }
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(tx.object_store(STORE)?.put_with_key(&record, &CURRENT.into())?);
    settled(&tx).await?;
    let snapshot = Editor::try_default()
        .and_then(|mut editor| editor.begin_save())
        .map_err(|error| JsValue::from_str(&error_text(error)))?;
    let outcome = write(&db, ui, snapshot.token(), None, false, record.clone().into()).await?;
    if outcome != WriteOutcome::Stale {
        return Err("foreign token wrote project".into());
    }
    let current_save = ui
        .editor
        .try_update(Editor::begin_save)
        .ok_or("editor disposed during save fixture")?
        .map_err(error_text)?;
    let conflict_result = write(&db, ui, current_save.token(), None, false, record.into()).await?;
    if conflict_result != WriteOutcome::Conflict {
        return Err("concurrent stored writer was overwritten".into());
    }
    let conflict_read = db.transaction_with_str(STORE)?;
    let stored = request(&conflict_read.object_store(STORE)?.get(&CURRENT.into())?).await?;
    if envelope(&stored)?.as_deref() != Some("external-writer") {
        return Err("conflict changed stored bytes".into());
    }
    quota_case(&db, ui, current_save.token()).await?;
    // The public restore rejects corrupt complete-project records atomically.
    let before = ui.editor.with_untracked(Editor::accepted_config_key);
    restore(ui);
    until(|| !ui.project_store.busy.get_untracked()).await?;
    if ui.editor.with_untracked(Editor::accepted_config_key) != before || !ui.conflict.get_untracked() {
        return Err("invalid restore replaced accepted editor or hid conflict".into());
    }
    let delete_record = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(delete_record.object_store(STORE)?.delete(&CURRENT.into())?);
    settled(&delete_record).await?;
    // A valid restore finishing after a user edit must keep that newer edit.
    let saved = ui
        .editor
        .try_update(Editor::begin_save)
        .ok_or("editor disposed during save fixture")?
        .map_err(error_text)?;
    let valid = saved_fixture(&saved)?;
    let write_fixture = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(
        write_fixture
            .object_store(STORE)?
            .put_with_key(&valid, &CURRENT.into())?,
    );
    settled(&write_fixture).await?;
    restore(ui);
    race_edit(ui);
    let newer = ui.editor.with_untracked(Editor::accepted_config_key);
    until(|| !ui.project_store.busy.get_untracked()).await?;
    if ui.editor.with_untracked(Editor::accepted_config_key) != newer || !ui.conflict.get_untracked() {
        return Err("late restore replaced current edits".into());
    }
    let clear_fixture = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(clear_fixture.object_store(STORE)?.delete(&CURRENT.into())?);
    settled(&clear_fixture).await?;
    db.close();
    ui.conflict.set(false);
    ui.project_store.base.set(None);
    // Keep the actual write waiting for its lock while checking the mounted controls.
    let handles = *ui;
    originals::locked(async move {
        let save_button = browser_tests::document()?
            .query_selector(".statusbar button")?
            .ok_or("Missing project save")?;
        save(&handles, true);
        tick().await?;
        save(&handles, true);
        if !save_button.has_attribute("disabled")
            || save_button.get_attribute("aria-busy").as_deref() != Some("true")
            || !handles.project_store.busy.get_untracked()
            || handles.project_store.pending.get_untracked()
        {
            return Err("Manual Save must stay disabled while another write owns storage".into());
        }
        Ok(())
    })
    .await?;
    until(|| !ui.project_store.busy.get_untracked()).await?;
    tick().await?;
    check_saved_controls()?;
    ui.notice.error("Notice kept for review".into());
    tick().await?;
    browser_tests::dismiss_error()?;
    tick().await?;
    if browser_tests::document()?.query_selector(".notice[hidden]")?.is_none() {
        return Err("Dismissal left the notice visible".into());
    }
    Ok(())
}

#[cfg(feature = "browser-tests")]
/// Return success when the completed write restores Save and publishes its confirmation.
///
/// # Errors
/// Return a browser error for missing confirmation or stuck busy controls.
fn check_saved_controls() -> Result<(), JsValue> {
    use super::browser_tests;
    if browser_tests::document()?
        .query_selector(".statusbar button:enabled")?
        .is_none()
        || browser_tests::document()?.query_selector(".notice-success")?.is_none()
    {
        return Err("Manual Save did not recover after the write".into());
    }
    Ok(())
}

#[cfg(feature = "browser-tests")]
/// Return an admitted IDB record for `saved` to exercise a late restore.
///
/// # Errors
/// Report encoding or JavaScript property errors.
fn saved_fixture(saved: &SaveRequest) -> Result<js_sys::Object, JsValue> {
    let valid = js_sys::Object::new();
    if !Reflect::set(&valid, &"envelope".into(), &saved.json().into())? {
        return Err("Browser rejected property assignment".into());
    }
    let bytes = saved
        .project()
        .encode(ExportMode::ConvertedOnly)
        .map_err(|error| format!("fixture encode failed: {error:?}"))?;
    if !Reflect::set(&valid, &"project".into(), &js_sys::Uint8Array::from(bytes.as_slice()))? {
        return Err("Browser rejected property assignment".into());
    }
    Ok(valid)
}

#[cfg(feature = "browser-tests")]
/// Publish a competing edit to `ui` during the restore fixture.
///
/// # Panics
/// Assert that the newer revision was accepted before the read completes.
fn race_edit(ui: &Ui) {
    use super::RawField;
    ui.editor.update(|editor| {
        assert_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::ViewName(editor.selection().view),
                "Newer edit".into(),
            ),
            Ok(editor.revision()),
            "race edit must publish the newer revision"
        );
    });
}

#[cfg(feature = "browser-tests")]
/// Inject a quota exception during a save of `ui` with `token` to `db`.
///
/// Return success when failed storage preserves the earlier committed value.
///
/// # Errors
/// Report setup, write or rollback failures on this isolated origin.
// CLIPPY-LOCAL W038 — The injected JS method must remain installed until the browser write settles.
#[expect(
    clippy::future_not_send,
    reason = "The injected JS method must remain installed until the browser write settles"
)]
async fn quota_case(
    db: &web_sys::IdbDatabase,
    ui: &Ui,
    token: SaveToken,
) -> Result<(), JsValue> {
    // Inject the browser quota exception at the native store.put boundary.
    let constructor = Reflect::get(
        web_sys::window().ok_or("missing test window")?.as_ref(),
        &"IDBObjectStore".into(),
    )?;
    let prototype = Reflect::get(&constructor, &"prototype".into())?;
    let old_put = Reflect::get(&prototype, &"put".into())?;
    let quota = web_sys::DomException::new_with_message_and_name("injected quota", "QuotaExceededError")?;
    let fail =
        Closure::<dyn FnMut(JsValue, JsValue) -> Result<JsValue, JsValue>>::new(move |_, _| Err(quota.clone().into()));
    if !Reflect::set(&prototype, &"put".into(), fail.as_ref())? {
        return Err("Browser rejected property assignment".into());
    }
    let failed = write(
        db,
        ui,
        token,
        Some("external-writer".into()),
        false,
        js_sys::Object::new().into(),
    )
    .await;
    if !Reflect::set(&prototype, &"put".into(), &old_put)? {
        return Err("Browser rejected property assignment".into());
    }
    if failed? != WriteOutcome::Failed {
        return Err("quota failure reported saved".into());
    }
    let tx = db.transaction_with_str(STORE)?;
    let stored = request(&tx.object_store(STORE)?.get(&CURRENT.into())?).await?;
    if envelope(&stored)?.as_deref() != Some("external-writer") {
        return Err("quota failure replaced committed bytes".into());
    }
    Ok(())
}
