//! Atomic complete-project persistence. One current IDB record, one writer per UI.
use std::cell::Cell;
use std::rc::Rc;

use dashboard_config_tools::project::{ExportMode, MAX_PROJECT_BYTES};
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;

use super::idb::{CURRENT, PROJECTS as STORE, database, request, settled};
use super::*;
/// Per-UI restore/save serialization and optimistic stored-record conflict state.
#[derive(Clone, Copy)]
pub(super) struct State {
    /// Initial restore finished, including unavailable/corrupt outcomes; saves may now start.
    pub ready: RwSignal<bool>,
    /// This UI currently owns one restore/save operation.
    busy: RwSignal<bool>,
    /// Coalesced request to retry saving after readiness/current work completes.
    pending: RwSignal<bool>,
    /// Last observed or successfully written envelope; absent means no known prior record.
    base: RwSignal<Option<String>>,
}
impl State {
    /// Returns unready, idle storage state with no queued save or expected stored envelope.
    pub(super) fn new() -> Self {
        Self {
            ready: RwSignal::new(false),
            busy: RwSignal::new(false),
            pending: RwSignal::new(false),
            base: RwSignal::new(None),
        }
    }
}
/// Returns `record`'s bounded envelope string, or `None` only for an undefined record.
/// Reflection, wrong types, conversion and byte-bound failures return JS errors; checks
/// JS code-unit length before allocating Rust text, then enforces MAX_SAVED_BYTES UTF-8.
fn envelope(record: &JsValue) -> Result<Option<String>, JsValue> {
    if record.is_undefined() {
        return Ok(None);
    }
    let value = js_sys::Reflect::get(record, &"envelope".into())?;
    if !value.is_string() {
        return Err(JsValue::NULL);
    }
    let js: js_sys::JsString = value.unchecked_into();
    if js.length() as usize > MAX_SAVED_BYTES {
        return Err(JsValue::NULL);
    }
    let text = js.as_string().ok_or(JsValue::NULL)?;
    if text.len() > MAX_SAVED_BYTES {
        return Err(JsValue::NULL);
    }
    Ok(Some(text))
}
/// Starts initial complete-project restore for `ui` under the origin lock and one
/// materialization lease. Publishes only if the captured editor stamp is unchanged
/// and ready. Corrupt or late records and owner exhaustion retain the current editor
/// and block queued replacement. Exhaustion requests a reload without blaming stored data.
/// Storage failure reports unavailability, marks initialization ready and may service a
/// queued save. Disposed UI suppresses completion; persistent bytes are never repaired here.
pub(super) fn restore(ui: Ui) {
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
                let value = js_sys::Reflect::get(&record, &"project".into()).ok()?;
                let array = value.dyn_into::<js_sys::Uint8Array>().ok()?;
                if array.length() as usize > MAX_PROJECT_BYTES {
                    return None;
                }
                let project = dashboard_config_tools::project::Project::decode(&array.to_vec()).ok()?;
                let project = originals::restore_locked(project, &record).await.ok()?;
                Some(Editor::from_prepared_project_saved(project, &text))
            }
            .await;
            Ok((record, decoded))
        })
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        let mut conflict = false;
        match result {
            Ok((record, decoded)) => {
                match envelope(&record) {
                    Ok(Some(text)) => {
                        ui.project_store.base.set(Some(text.clone()));
                        match decoded {
                            Some(Ok(editor))
                                if ui
                                    .editor
                                    .with_untracked(|e| e.stamp() == stamp && e.action_readiness().block.is_none()) =>
                            {
                                ui.editor.set(editor);
                                ui.saved_bytes.set(Some(text));
                                ui.notice
                                    .set("Complete Studio project restored from this browser.".into());
                            }
                            Some(Ok(_)) => {
                                conflict = true;
                                ui.notice.set(
                                    "A saved project is available, but you already started editing. Current edits \
                                     were kept; Save here explicitly replaces the stored project."
                                        .into(),
                                );
                            }
                            Some(Err(EditorError::CounterExhausted)) => {
                                conflict = true;
                                ui.notice.set(
                                    "Studio ran out of editor identities. Export current edits and reload to restore \
                                     the saved project."
                                        .into(),
                                );
                            }
                            Some(Err(_)) | None => {
                                conflict = true;
                                ui.notice.set(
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
            }
            Err(_) => {
                ui.notice.set(
                    "Complete-project browser storage is unavailable or busy. Close older Studio tabs and retry Save; \
                     export .eavp to keep your work."
                        .into(),
                );
                ui.storage_read_outcome(
                    StorageArea::Draft,
                    Err(StorageIssue::Failure(StorageFailure::Unavailable)),
                );
            }
        }
        ui.conflict.set(conflict);
        ui.project_store.ready.set(true);
        ui.project_store.busy.set(false);
        if ui.project_store.pending.get_untracked() && !conflict {
            save(ui, false);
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
/// Writes `record` through `db` for current `ui` save `token`. Within one readwrite
/// transaction, compares the prior envelope to `base` unless `replace` is explicit.
/// Returns classified stale/conflict/failed outcomes; transaction/store/request creation
/// errors return JS errors. Only complete upgrades queued put to acknowledged Written.
/// Cancellation attempts abort through settlement ownership; failure need not prove rollback.
async fn write(
    db: &web_sys::IdbDatabase,
    ui: Ui,
    token: SaveToken,
    base: Option<String>,
    replace: bool,
    record: JsValue,
) -> Result<WriteOutcome, JsValue> {
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    let store = tx.object_store(STORE)?;
    let get = store.get(&CURRENT.into())?;
    let outcome = Rc::new(Cell::new(WriteOutcome::Failed));
    let result = outcome.clone();
    let put_store = store.clone();
    let transaction = tx.clone();
    let observed = get.clone();
    let read = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        if ui.editor.try_with_untracked(|e| e.save_is_current(token)) != Some(true) {
            result.set(WriteOutcome::Stale);
            if transaction.abort().is_err() {
                browser_warning("Browser transaction abort unavailable");
            };
            return;
        }
        let previous = observed.result().and_then(|r| envelope(&r));
        if !replace && previous.as_ref().ok() != Some(&base) {
            result.set(WriteOutcome::Conflict);
            if transaction.abort().is_err() {
                browser_warning("Browser transaction abort unavailable");
            };
            return;
        }
        match put_store.put_with_key(&record, &CURRENT.into()) {
            Ok(_) => result.set(WriteOutcome::Written),
            Err(_) => {
                if transaction.abort().is_err() {
                    browser_warning("Browser transaction abort unavailable");
                };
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
/// Captures and asynchronously saves `ui`'s admitted project; `replace` explicitly
/// bypasses the stored-envelope conflict check. Busy/unready calls coalesce into a
/// later ordinary save, without retaining replacement authority. Keeps immutable source
/// references pinned through transaction completion and acknowledges only the captured token.
/// Failure retains current/stored work as observed and requests export/reload; completion
/// may queue the newest save unless a cross-tab conflict blocks it.
pub(super) fn save(
    ui: Ui,
    replace: bool,
) {
    let state = ui.project_store;
    if !state.ready.get_untracked() || state.busy.get_untracked() {
        state.pending.set(true);
        return;
    }
    if ui.conflict.get_untracked() && !replace {
        return;
    }
    state.pending.set(false);
    let mut prepared = None;
    ui.editor.update(|e| prepared = e.begin_save().ok());
    let Some(snapshot) = prepared else {
        return;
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
                .map_err(|_| JsValue::NULL)?;
            let record = js_sys::Object::new();
            if !js_sys::Reflect::set(&record, &"envelope".into(), &text.clone().into())? {
                return Err("Browser rejected property assignment".into());
            };
            if !js_sys::Reflect::set(&record, &"project".into(), &js_sys::Uint8Array::from(bytes.as_slice()))? {
                return Err("Browser rejected property assignment".into());
            };
            if let Some(reference) = snapshot.project().artwork().and_then(|a| a.original_reference()) {
                if !js_sys::Reflect::set(&record, &"original".into(), &reference.key().into())? {
                    return Err("Browser rejected property assignment".into());
                };
            }
            originals::locked(async move {
                // Keep this immutable capture pinned through the transaction completion.
                let _snapshot = snapshot;
                let db = database().await?;
                let result = write(&db, ui, token, base, replace, record.into()).await;
                db.close();
                result
            })
            .await
        }
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        match result {
            Ok(WriteOutcome::Written) => {
                state.base.set(Some(text.clone()));
                ui.saved_bytes.set(Some(text));
                ui.conflict.set(false);
                ui.editor.update(|e| {
                    let _ = e.acknowledge_save(token, Ok(()));
                });
                ui.storage_outcome(StorageArea::Draft, Ok(()));
            }
            Ok(WriteOutcome::Stale) => (),
            Ok(WriteOutcome::Conflict) => {
                ui.conflict.set(true);
                ui.editor.update(|e| {
                    let _ = e.acknowledge_save(token, Err(StorageFailure::Unavailable));
                });
                ui.notice.set(
                    "Another tab changed the stored project. Export your edits or use Save here to replace that \
                     record."
                        .into(),
                );
                ui.storage_outcome(StorageArea::Draft, Err(StorageIssue::Conflict));
            }
            _ => {
                ui.editor.update(|e| {
                    let _ = e.acknowledge_save(token, Err(StorageFailure::Unavailable));
                });
                ui.notice.set(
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
        state.busy.set(false);
        if state.pending.get_untracked() && !ui.conflict.get_untracked() {
            save(ui, false);
        }
    });
}

/// Captures `ui`'s accepted project and requests a download using `mode`. Complete
/// mode materializes/verifies retained originals under a single materialization lease;
/// converted-only mode excludes originals without removing them from Studio. Later edits
/// do not change the captured export. Admission, source and download failures show notices;
/// a started browser download is not proof the user saved the file.
pub(super) fn export(
    ui: Ui,
    mode: ExportMode,
) {
    let project = match ui.editor.with_untracked(Editor::accepted_project) {
        Ok(p) => p,
        Err(e) => {
            ui.notice.set(error_text(e));
            return;
        }
    };
    let lease = match originals::Materialization::acquire() {
        Ok(lease) => lease,
        Err(_) => {
            ui.notice
                .set("Another original-artwork operation is running. Try again when it finishes.".into());
            return;
        }
    };
    spawn_local(async move {
        let _lease = lease;
        let result = async {
            let project = if mode == ExportMode::Complete {
                originals::materialize(project).await?
            } else {
                project
            };
            project.encode(mode).map_err(|_| JsValue::NULL)
        }
        .await;
        if ui.editor.try_with_untracked(Editor::stamp).is_none() {
            return;
        }
        match result {
            Ok(bytes) => {
                match io::download(
                    ui,
                    if mode == ExportMode::Complete {
                        "dashboard.eavp"
                    } else {
                        "dashboard-converted.eavp"
                    },
                    "application/octet-stream",
                    &bytes,
                ) {
                    Ok(()) => {
                        ui.event(Notice::info(
                            Category::ImportExport,
                            "project.exported",
                            Some("Project"),
                            format!("Project download started: {} bytes", bytes.len()),
                        ));
                        ui.notice.set(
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
                            .set("Project download could not start. Check browser download permissions.".into())
                    }
                }
            }
            Err(_) => {
                ui.notice.set(
                    "Original artwork could not be loaded or verified. Complete export was not created; your current \
                     project is unchanged."
                        .into(),
                )
            }
        }
    });
}

#[cfg(feature = "browser-tests")]
/// Returns success after real-IDB stale-token/conflict/quota/late-restore regressions
/// against `ui`; JS failures return errors and fixture assumptions may panic. Mutates
/// the current project record and temporarily replaces native put; isolated test origin only.
pub(super) async fn browser_cases(ui: Ui) -> Result<(), JsValue> {
    use super::browser_tests::until;
    let db = database().await?;
    let record = js_sys::Object::new();
    if !js_sys::Reflect::set(&record, &"envelope".into(), &"external-writer".into())? {
        return Err("Browser rejected property assignment".into());
    };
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
    let mut snapshot = None;
    ui.editor.update(|e| snapshot = Some(e.begin_save().unwrap()));
    let snapshot = snapshot.unwrap();
    let outcome = write(&db, ui, snapshot.token(), None, false, record.into()).await?;
    if outcome != WriteOutcome::Conflict {
        return Err("concurrent stored writer was overwritten".into());
    }
    let tx = db.transaction_with_str(STORE)?;
    let stored = request(&tx.object_store(STORE)?.get(&CURRENT.into())?).await?;
    if envelope(&stored)?.as_deref() != Some("external-writer") {
        return Err("conflict changed stored bytes".into());
    }
    // Inject the browser quota exception at the native store.put boundary.
    let constructor = js_sys::Reflect::get(&web_sys::window().unwrap(), &"IDBObjectStore".into())?;
    let prototype = js_sys::Reflect::get(&constructor, &"prototype".into())?;
    let old_put = js_sys::Reflect::get(&prototype, &"put".into())?;
    let fail = Closure::<dyn FnMut(JsValue, JsValue) -> Result<JsValue, JsValue>>::new(|_, _| {
        Err(
            web_sys::DomException::new_with_message_and_name("injected quota", "QuotaExceededError")
                .unwrap()
                .into(),
        )
    });
    if !js_sys::Reflect::set(&prototype, &"put".into(), fail.as_ref())? {
        return Err("Browser rejected property assignment".into());
    };
    let failed = write(
        &db,
        ui,
        snapshot.token(),
        Some("external-writer".into()),
        false,
        js_sys::Object::new().into(),
    )
    .await;
    if !js_sys::Reflect::set(&prototype, &"put".into(), &old_put)? {
        return Err("Browser rejected property assignment".into());
    };
    if failed? != WriteOutcome::Failed {
        return Err("quota failure reported saved".into());
    }
    let tx = db.transaction_with_str(STORE)?;
    let stored = request(&tx.object_store(STORE)?.get(&CURRENT.into())?).await?;
    if envelope(&stored)?.as_deref() != Some("external-writer") {
        return Err("quota failure replaced committed bytes".into());
    }
    // The public restore rejects corrupt complete-project records atomically.
    let before = ui.editor.with_untracked(Editor::accepted_config_key);
    restore(ui);
    until(|| !ui.project_store.busy.get_untracked()).await;
    if ui.editor.with_untracked(Editor::accepted_config_key) != before || !ui.conflict.get_untracked() {
        return Err("invalid restore replaced accepted editor or hid conflict".into());
    }
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(tx.object_store(STORE)?.delete(&CURRENT.into())?);
    settled(&tx).await?;
    // A valid restore finishing after a user edit must keep that newer edit.
    let mut saved = None;
    ui.editor.update(|e| saved = Some(e.begin_save().unwrap()));
    let saved = saved.unwrap();
    let valid = js_sys::Object::new();
    if !js_sys::Reflect::set(&valid, &"envelope".into(), &saved.json().into())? {
        return Err("Browser rejected property assignment".into());
    };
    let bytes = saved.project().encode(ExportMode::ConvertedOnly).unwrap();
    if !js_sys::Reflect::set(&valid, &"project".into(), &js_sys::Uint8Array::from(bytes.as_slice()))? {
        return Err("Browser rejected property assignment".into());
    };
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(tx.object_store(STORE)?.put_with_key(&valid, &CURRENT.into())?);
    settled(&tx).await?;
    restore(ui);
    ui.editor.update(|e| {
        assert_eq!(
            e.set_raw(
                e.field_token(),
                RawField::ViewName(e.selection().view),
                "Newer edit".into(),
            )
            .unwrap(),
            e.revision()
        );
    });
    let newer = ui.editor.with_untracked(Editor::accepted_config_key);
    until(|| !ui.project_store.busy.get_untracked()).await;
    if ui.editor.with_untracked(Editor::accepted_config_key) != newer || !ui.conflict.get_untracked() {
        return Err("late restore replaced current edits".into());
    }
    let tx = db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)?;
    drop(tx.object_store(STORE)?.delete(&CURRENT.into())?);
    settled(&tx).await?;
    db.close();
    ui.conflict.set(false);
    ui.project_store.base.set(None);
    Ok(())
}
