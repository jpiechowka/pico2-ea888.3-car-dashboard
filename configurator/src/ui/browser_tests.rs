//! Browser-only validation driver. Excluded from ordinary production builds.
use alloc::rc::Rc;
use core::cell::Cell;
use std::panic::set_hook;

use dashboard_configurator::config::{default_config, default_widget};
use dashboard_core::startup::StartupTheme;
use js_sys::Reflect;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

use super::{
    Channel,
    Command,
    Edit,
    Editor,
    FieldKey,
    Geometry,
    GetUntracked as _,
    JsCast as _,
    LedPatternKind,
    Orientation,
    Placement,
    PreviewMode,
    Registry,
    RenderIssue,
    Selection,
    Set as _,
    Span,
    TargetOwner,
    Ui,
    WithUntracked as _,
    Workspace,
    WorkspaceState,
    ble_browser_tests,
    browser_warning,
    command_palette,
    console,
    error_text,
    helper,
    idb,
    originals,
    project_io,
    startup_artwork,
    workspaces,
};

/// Return the isolated harness document.
///
/// # Errors
/// Return an error if the window or document is unavailable.
pub(super) fn document() -> Result<web_sys::Document, JsValue> {
    web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| "Studio document missing".into())
}

/// Yield through a browser timer requesting a 10-ms delay. Scheduling may take longer.
///
/// # Errors
/// Return an error for a missing window, failed schedule or unexpected completion.
// CLIPPY-LOCAL W024 — Timer settlement uses the originating window's JS promise.
#[expect(
    clippy::future_not_send,
    reason = "Timer settlement uses the originating window's JS promise"
)]
pub(super) async fn tick() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("Test window missing")?;
    let mut timer = None;
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        timer = Some(window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 10));
    });
    check(
        timer.ok_or("Timer executor did not run")?? > 0_i32,
        "test timer was not scheduled",
    )?;
    check(JsFuture::from(promise).await?.is_undefined(), "unexpected timer result")
}

/// Poll `ready` at most 500 times with 10-ms timer yields.
///
/// # Errors
/// Return an error on a timer failure or exhaustion of the nominal five seconds of waits.
pub(super) async fn until(mut ready: impl FnMut() -> bool) -> Result<(), JsValue> {
    for _ in 0_i32..500_i32 {
        if ready() {
            return Ok(());
        }
        tick().await?;
    }
    Err("browser condition exceeded five seconds".into())
}
/// Require `value` to hold.
///
/// # Errors
/// Return a JS error containing `label` on failure.
fn check(
    value: bool,
    label: &str,
) -> Result<(), JsValue> {
    if value { Ok(()) } else { Err(label.into()) }
}
/// Starts the asynchronous suite against mounted `handles` only with the exact test query and isolated-server
/// handshake. Installs a panic hook and posts results; handshake failure leaves the suite inert.
pub(super) fn launch(handles: &Ui) {
    let ui = *handles;
    // A test-feature build accidentally served on the user's origin must remain inert.
    let Some(window) = web_sys::window() else {
        return;
    };
    if window.location().search().ok().as_deref() != Some("?browser-tests=1") {
        return;
    }
    set_hook(Box::new(|info| {
        console::error_1(&format!("browser test panic: {info}").into());
    }));
    wasm_bindgen_futures::spawn_local(async move {
        let handshake = async {
            let response = JsFuture::from(window.fetch_with_str("/__test_environment"))
                .await?
                .dyn_into::<web_sys::Response>()?;
            if !response.ok() {
                return Err(JsValue::NULL);
            }
            let marker = JsFuture::from(response.text()?).await?;
            check(
                marker.as_string().as_deref() == Some("dashboard-studio-isolated-browser-tests-v1"),
                "test server handshake rejected",
            )
        }
        .await;
        if handshake.is_err() {
            return;
        }
        let result = async {
            until(|| ui.project_store.ready() && ui.canvas.get_untracked().is_some()).await?;
            run(&ui).await
        }
        .await;
        let text = match result {
            Ok(()) => "PASS browser failure suite".to_owned(),
            Err(failure) => format!("FAIL {failure:?}"),
        };
        console::log_1(&text.clone().into());
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        init.set_body(&JsValue::from_str(&text));
        if JsFuture::from(window.fetch_with_str_and_init("/__result", &init))
            .await
            .is_err()
        {
            console::warn_1(&"Browser test report delivery failed".into());
        }
    });
}
/// Posts `label` to the isolated server progress endpoint; reports fetch failures and returns after the request
/// settles. A missing window also emits a diagnostic.
// CLIPPY-LOCAL W025 — Fixture progress awaits a local browser Fetch.
#[expect(clippy::future_not_send, reason = "Fixture progress awaits a local browser Fetch")]
pub(super) async fn progress(label: &str) {
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&label.into());
    let Some(window) = web_sys::window() else {
        browser_warning("Missing test window during progress update");
        return;
    };
    if JsFuture::from(window.fetch_with_str_and_init("/__progress", &init))
        .await
        .is_err()
    {
        console::warn_1(&"Browser test report delivery failed".into());
    }
}
/// Runs storage, worker, helper fixture, canvas-failure and real DOM regressions against `ui`; returns the
/// first JavaScript/assertion failure.
///
/// Mutates isolated test storage and editor state, with no physical device operations.
///
/// # Errors
/// Return the first storage, worker, transport, canvas or DOM regression failure.
// CLIPPY-LOCAL W026 — The suite awaits a live canvas and IndexedDB callbacks.
#[expect(
    clippy::future_not_send,
    reason = "The suite awaits a live canvas and IndexedDB callbacks"
)]
async fn run(ui: &Ui) -> Result<(), JsValue> {
    super::controls::check_slot_order()?;
    progress("RUN IDB blocked upgrade and retry").await;
    idb::browser_cases().await?;
    progress("RUN IDB abort").await;
    abort_case().await?;
    progress("RUN project_io").await;
    project_io::browser_cases(ui).await?;
    progress("RUN originals").await;
    originals::browser_cases().await?;
    progress("RUN helper").await;
    helper::browser_cases().await?;
    progress("RUN startup_artwork").await;
    startup_artwork::browser_cases(ui).await?;
    progress("RUN canvas failure").await;
    canvas_failure_case(ui)?;
    progress("RUN DOM repair").await;
    dom_cases(ui).await?;
    progress("RUN persistent panels and startup draft").await;
    persistent_panel_cases(ui).await?;
    progress("RUN BLE DOM and protocol fixtures").await;
    ble_browser_tests::run(ui).await?;
    progress("RUN occupancy geometry").await;
    occupancy_cases(ui).await?;
    progress("RUN inspected widget geometry").await;
    Box::pin(inspected_geometry_cases(ui)).await?;
    Ok(())
}

/// Verify the mounted error replaced the earlier confirmation and click its dismissal control.
///
/// # Errors
/// Return a browser error for missing feedback, unavailable dismissal or stale state.
pub(super) fn dismiss_error() -> Result<(), JsValue> {
    let notice = document()?
        .query_selector(".notice-error")?
        .ok_or("Missing error state")?;
    check(
        notice
            .text_content()
            .is_some_and(|text| text.contains("Notice kept for review")),
        "Missing notice",
    )?;
    notice
        .query_selector("button")?
        .ok_or("Missing dismissal")?
        .dyn_into::<web_sys::HtmlElement>()?
        .click();
    Ok(())
}

/// Confirm a successful put followed by abort leaves committed bytes intact.
///
/// Return success when readback proves rollback.
///
/// # Errors
/// Report missing abort delivery, transaction failures or an unexpected stored value.
// CLIPPY-LOCAL W042 — Native abort dispatch and readback use the same local database connection.
#[expect(
    clippy::future_not_send,
    reason = "Native abort dispatch and readback use the same local database connection"
)]
async fn abort_case() -> Result<(), JsValue> {
    // A successful request followed by abort must never masquerade as a commit.
    let db = idb::database().await?;
    let tx = db.transaction_with_str_and_mode(idb::PROJECTS, web_sys::IdbTransactionMode::Readwrite)?;
    drop(
        tx.object_store(idb::PROJECTS)?
            .put_with_key(&"old".into(), &"abort-case".into())?,
    );
    idb::settled(&tx).await?;
    let aborting_tx = db.transaction_with_str_and_mode(idb::PROJECTS, web_sys::IdbTransactionMode::Readwrite)?;
    let put = aborting_tx
        .object_store(idb::PROJECTS)?
        .put_with_key(&"new".into(), &"abort-case".into())?;
    let abort_tx = aborting_tx.clone();
    let aborted = Rc::new(Cell::new(false));
    let observed = Rc::clone(&aborted);
    let abort = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| observed.set(abort_tx.abort().is_ok()));
    put.set_onsuccess(Some(abort.as_ref().unchecked_ref()));
    check(
        idb::settled(&aborting_tx).await.is_err(),
        "aborted transaction reported committed",
    )?;
    put.set_onsuccess(None);
    check(aborted.get(), "test did not abort after successful put")?;
    let read_tx = db.transaction_with_str(idb::PROJECTS)?;
    let value = idb::request(&read_tx.object_store(idb::PROJECTS)?.get(&"abort-case".into())?).await?;
    check(
        value.as_string().as_deref() == Some("old"),
        "abort replaced committed bytes",
    )?;
    db.close();
    Ok(())
}

/// Force a draw exception in the mounted `ui` canvas and restore its method.
///
/// Return success when failed drawing has revoked interaction targets.
///
/// # Errors
/// Fail on an absent context, failed exception injection or stale hit targets.
fn canvas_failure_case(ui: &Ui) -> Result<(), JsValue> {
    // Actual canvas method throws; the production adapter must revoke hit targets.
    ui.write_canvas(&vec![0; 320 * 240 * 4], Geometry::Landscape, PreviewMode::Appearance)
        .map_err(|issue| format!("healthy canvas write failed: {issue:?}"))?;
    check(
        ui.canvas_current(),
        "healthy canvas did not publish interaction targets",
    )?;
    let canvas = ui.canvas.get_untracked().ok_or("Missing test canvas")?;
    let context = canvas.get_context("2d")?.ok_or("Missing 2D context")?;
    let previous = Reflect::get(&context, &"putImageData".into())?;
    let failure =
        Closure::<dyn FnMut() -> Result<(), JsValue>>::new(|| Err(JsValue::from_str("injected canvas write failure")));
    if !Reflect::set(&context, &"putImageData".into(), failure.as_ref())? {
        return Err("Browser rejected property assignment".into());
    }
    let result = ui.write_canvas(&vec![0; 320 * 240 * 4], Geometry::Landscape, PreviewMode::Appearance);
    if !Reflect::set(&context, &"putImageData".into(), &previous)? {
        return Err("Browser rejected property assignment".into());
    }
    check(result == Err(RenderIssue::CanvasDraw), "canvas failure was swallowed")?;
    check(!ui.canvas_current(), "failed pixels published interactive targets")?;
    Ok(())
}

/// Build the inspected widget in `widget_shape` while the first view uses `selected_shape`.
/// `state` selects an independent view, matching selection or rejected placement.
///
/// Return the initialized editor for the requested selection state.
///
/// # Errors
/// Reject malformed fixtures or a retained-placement case accepted by mistake.
fn inspection_editor(
    selected_shape: Orientation,
    widget_shape: Orientation,
    state: i32,
) -> Result<Editor, JsValue> {
    use dashboard_configurator::config::View;
    let mut raw = default_config();
    raw.orientation = selected_shape;
    raw.widgets.clear();
    raw.views
        .push(View {
            id: 2,
            name: "Inspected".try_into().map_err(|_capacity| "fixture label too long")?,
            orientation: Some(widget_shape),
        })
        .map_err(|_capacity| "geometry fixture capacity exceeded")?;
    raw.widgets
        .push(default_widget(
            Channel::Oil,
            41,
            2,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        ))
        .map_err(|_capacity| "geometry fixture capacity exceeded")?;
    let mut editor = Editor::new(raw).map_err(error_text)?;
    match state {
        1_i32 => {
            let selected_revision = editor.select(Selection {
                view: 2,
                widget: Some(41),
            });
            check(
                selected_revision == Ok(editor.revision()),
                "widget selection must update the editor",
            )?;
        }
        2_i32 => {
            check(
                editor
                    .apply(Edit::MoveWidget {
                        id: 41,
                        view: 2,
                        column: 0,
                        row: 99,
                    })
                    .is_err(),
                "invalid placement fixture unexpectedly admitted",
            )?;
        }
        0_i32 => {}
        _ => return Err("unknown inspected widget case".into()),
    }
    Ok(editor)
}

/// Exercises Find and actual axis-change DOM handlers for a widget whose view may differ from selection.
///
/// Both shapes, current selection and retained invalid placement must expose their own candidate grid; valid
/// repairs and duplication use the widget's view, while orphan JSON stays read-only. Replaces `ui` with
/// isolated in-memory fixtures and returns the first failure.
///
/// # Errors
/// Return the first rejected fixture, DOM failure or incorrect inspection result.
// CLIPPY-LOCAL W027 — Inspected controls retain DOM references across render yields.
#[expect(
    clippy::future_not_send,
    reason = "Inspected controls retain DOM references across render yields"
)]
async fn inspected_geometry_cases(ui: &Ui) -> Result<(), JsValue> {
    let doc = document()?;
    for (selected_shape, widget_shape, columns, rows) in [
        (Orientation::Landscape, Orientation::Portrait, 2_u8, 4_u8),
        (Orientation::Portrait, Orientation::Landscape, 4_u8, 2_u8),
    ] {
        for state in 0_i32..3_i32 {
            let editor = inspection_editor(selected_shape, widget_shape, state)?;
            let selected = editor.selection();
            ui.inspection.set(None);
            ui.error_inspection.set(None);
            ui.editor.set(editor);
            tick().await?;
            let target = ui
                .editor
                .with_untracked(|model| Registry::target(model, FieldKey::Row, TargetOwner::Widget(0)))
                .map_err(|cause| format!("inspection target unavailable: {cause:?}"))?;
            check(
                command_palette::execute_current(ui, Command::Find(target)),
                "Find widget failed",
            )?;
            tick().await?;
            check(
                ui.editor.with_untracked(Editor::selection) == selected,
                "Find changed editor selection",
            )?;
            if selected_shape == Orientation::Landscape && state == 0_i32 {
                progress("CHECK inspected portrait widget").await;
            }
            for (key, count) in [(FieldKey::Row, rows), (FieldKey::Column, columns)] {
                let select = doc
                    .get_element_by_id(&Registry::dom_id(key, TargetOwner::Widget(0)))
                    .ok_or_else(|| JsValue::from_str("inspected axis selector missing"))?
                    .dyn_into::<web_sys::HtmlSelectElement>()?;
                check(!select.disabled(), "inspected axis repair is disabled")?;
                let options = select.query_selector_all("option")?;
                let retained = u32::from(state == 2_i32 && key == FieldKey::Row);
                check(
                    Some(options.length()) == u32::from(count).checked_add(retained),
                    "inspected axis options used selected view geometry",
                )?;
                for index in 0..u32::from(count) {
                    let option = options
                        .item(index)
                        .ok_or("missing axis option")?
                        .dyn_into::<web_sys::Element>()?;
                    check(
                        option.get_attribute("value").as_deref() == Some(index.to_string().as_str()),
                        "inspected axis omitted a valid coordinate",
                    )?;
                    check(
                        !option.text_content().unwrap_or_default().contains("outside grid"),
                        "valid inspected coordinate marked outside grid",
                    )?;
                }
                select.set_value(&count.checked_sub(1).ok_or("empty coordinate range")?.to_string());
                if !select.dispatch_event(&web_sys::Event::new("change")?)? {
                    return Err("Browser test event was cancelled".into());
                }
                tick().await?;
            }
            let expected = Placement {
                column: columns.checked_sub(1).ok_or("empty grid width")?,
                row: rows.checked_sub(1).ok_or("empty grid height")?,
                span: Span::OneByOne,
            };
            check(
                ui.editor.with_untracked(|candidate_editor| {
                    !candidate_editor.has_invalid_draft()
                        && candidate_editor
                            .preview()
                            .config()
                            .widgets
                            .first()
                            .is_some_and(|widget| widget.placement == expected)
                }),
                "inspected valid move or retained repair did not commit",
            )?;
        }
    }
    duplicate_cases(ui, &doc).await?;
    orphan_case(ui, &doc).await
}

/// Check duplication into full and available views in `ui` using `doc` controls.
///
/// Return success when the inspected view alone determines duplication.
///
/// # Errors
/// Report fixture admission errors, missing controls and incorrect placement.
// CLIPPY-LOCAL W039 — Duplication reads the same document after each click.
#[expect(
    clippy::future_not_send,
    reason = "Duplication reads the same document after each click"
)]
async fn duplicate_cases(
    ui: &Ui,
    doc: &web_sys::Document,
) -> Result<(), JsValue> {
    use dashboard_configurator::config::View;
    for (selected_full, target_full) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut raw = default_config();
        if !selected_full {
            raw.widgets.clear();
        }
        raw.views
            .push(View {
                id: 2,
                name: "Duplicate".try_into().map_err(|_capacity| "fixture label too long")?,
                orientation: Some(Orientation::Portrait),
            })
            .map_err(|_capacity| "geometry fixture capacity exceeded")?;
        raw.widgets
            .push(default_widget(
                Channel::Oil,
                41,
                2,
                Placement {
                    column: 0,
                    row: 0,
                    span: Span::OneByOne,
                },
            ))
            .map_err(|_capacity| "geometry fixture capacity exceeded")?;
        let target_index = raw.widgets.len().checked_sub(1).ok_or("missing duplicate fixture")?;
        if target_full {
            for slot in 1..8_u8 {
                raw.widgets
                    .push(default_widget(
                        Channel::Oil,
                        41_u16.checked_add(u16::from(slot)).ok_or("fixture ID overflow")?,
                        2,
                        Placement {
                            column: slot.checked_rem(2).ok_or("invalid column count")?,
                            row: slot.checked_div(2).ok_or("invalid row count")?,
                            span: Span::OneByOne,
                        },
                    ))
                    .map_err(|_capacity| "geometry fixture capacity exceeded")?;
            }
        }
        let before = raw.widgets.len();
        ui.inspection.set(None);
        ui.error_inspection.set(None);
        ui.editor.set(Editor::new(raw).map_err(error_text)?);
        tick().await?;
        let target = ui
            .editor
            .with_untracked(|editor| Registry::target(editor, FieldKey::Row, TargetOwner::Widget(target_index)))
            .map_err(|cause| format!("duplicate inspection target unavailable: {cause:?}"))?;
        check(
            command_palette::execute_current(ui, Command::Find(target)),
            "Find duplicate target failed",
        )?;
        tick().await?;
        let button = doc
            .query_selector("#studio-widget-inspector .widget-actions button")?
            .ok_or_else(|| JsValue::from_str("visible duplicate button missing"))?
            .dyn_into::<web_sys::HtmlElement>()?;
        check(
            button.text_content().as_deref() == Some("Duplicate widget"),
            "wrong duplicate action target",
        )?;
        let before_key = ui.editor.with_untracked(Editor::accepted_config_key);
        let before_selection = ui.editor.with_untracked(Editor::selection);
        button.click();
        tick().await?;
        check(
            ui.editor.with_untracked(|editor| {
                !editor.has_invalid_draft()
                    && if target_full {
                        editor.accepted_config_key() == before_key && editor.selection() == before_selection
                    } else {
                        Some(editor.preview().config().widgets.len()) == before.checked_add(1)
                            && editor
                                .preview()
                                .config()
                                .widgets
                                .iter()
                                .filter(|widget| widget.view == 2)
                                .count()
                                == 2
                    }
            }),
            "inspected duplication searched the selected view",
        )?;
    }
    Ok(())
}

/// Check inspection of an orphan draft in `ui` on the test document `doc`.
///
/// Return success when the orphan stays read-only and the draft survives.
///
/// # Errors
/// Report invalid fixtures, dropped drafts and incorrectly granted edit authority.
// CLIPPY-LOCAL W040 — Orphan inspection must await reactive DOM publication.
#[expect(
    clippy::future_not_send,
    reason = "Orphan inspection must await reactive DOM publication"
)]
async fn orphan_case(
    ui: &Ui,
    doc: &web_sys::Document,
) -> Result<(), JsValue> {
    // An orphan in an unapplied JSON candidate stays inspectable without borrowing
    // the selected view's otherwise valid grid or gaining typed edit authority.
    let mut editor = Editor::try_default().map_err(|error| JsValue::from_str(&error_text(error)))?;
    let mut orphan = default_config();
    orphan.widgets.truncate(1);
    orphan.widgets.first_mut().ok_or("missing orphan widget")?.view = 99;
    let handle = editor.open_json().map_err(error_text)?;
    let parse = editor
        .set_json_text(
            handle,
            serde_json::to_string(&orphan).map_err(|error| error.to_string())?,
        )
        .map_err(error_text)?;
    editor.finish_json_parse(parse).map_err(error_text)?;
    ui.inspection.set(None);
    ui.error_inspection.set(None);
    ui.editor.set(editor);
    tick().await?;
    let target = ui
        .editor
        .with_untracked(|model| Registry::target(model, FieldKey::Row, TargetOwner::Widget(0)))
        .map_err(|cause| format!("orphan inspection target unavailable: {cause:?}"))?;
    check(
        command_palette::execute_current(ui, Command::Find(target)),
        "Find orphan failed",
    )?;
    tick().await?;
    check(ui.inspect_read_only(), "unapplied orphan gained typed edit authority")?;
    check(
        ui.inspected_widget().is_none(),
        "orphan gained unambiguous widget authority",
    )?;
    check(
        ui.editor.with_untracked(Editor::has_pending_json),
        "orphan JSON was discarded",
    )?;
    for key in [FieldKey::Row, FieldKey::Column] {
        check(
            doc.get_element_by_id(&Registry::dom_id(key, TargetOwner::Widget(0)))
                .is_none(),
            "orphan borrowed another view's editable grid",
        )?;
    }
    Ok(())
}
/// Exercises actual input/change wiring on `ui`, preserving accepted state during invalid text and repairing export
/// admission; returns DOM/assertion errors. Missing startup controls fail the test.
///
/// # Errors
/// Fail if mounted inputs are missing or edits violate admission and repair rules.
// CLIPPY-LOCAL W028 — Field repair awaits timers with mounted DOM nodes.
#[expect(
    clippy::future_not_send,
    reason = "Field repair awaits timers with mounted DOM nodes"
)]
async fn dom_cases(ui: &Ui) -> Result<(), JsValue> {
    let doc = document()?;
    let input = doc
        .query_selector(".view-controls label.field input")?
        .ok_or_else(|| JsValue::from_str("view name input missing"))?
        .dyn_into::<web_sys::HtmlInputElement>()?;
    let accepted = ui.editor.with_untracked(Editor::accepted_config_key);
    input.focus()?;
    check(
        doc.active_element()
            .is_some_and(|active| active.is_same_node(Some(input.as_ref()))),
        "view field did not receive focus",
    )?;
    input.set_value("THIS VIEW NAME IS FAR TOO LONG TO BE VALID");
    if !input.dispatch_event(&web_sys::Event::new("input")?)? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    check(
        ui.editor.with_untracked(Editor::has_invalid_draft),
        "DOM invalid input did not retain draft",
    )?;
    check(
        ui.editor.with_untracked(Editor::accepted_config_key) == accepted,
        "invalid input changed accepted configuration",
    )?;
    check(ui.snapshot_blocked(), "invalid DOM input enabled export")?;
    input.set_value("Repaired");
    if !input.dispatch_event(&web_sys::Event::new("input")?)? {
        return Err("Browser test event was cancelled".into());
    }
    input.blur()?;
    tick().await?;
    check(
        !ui.editor.with_untracked(Editor::has_invalid_draft),
        "DOM repair did not clear invalid draft",
    )?;
    check(!ui.snapshot_blocked(), "DOM repair left export blocked")?;
    let picker = doc
        .query_selector("select[aria-label='Startup animation']")?
        .ok_or("missing startup picker")?
        .dyn_into::<web_sys::HtmlSelectElement>()?;
    check(picker.length() == 5, "unexpected built-in animation count")?;
    for tag in [4_u8, 5, 6, 7, 8, 9] {
        picker.set_value(&tag.to_string());
        check(picker.value().is_empty(), "retired or missing artwork still selectable")?;
    }
    let mut legacy = ui.editor.with_untracked(Editor::startup_profile);
    legacy.theme = StartupTheme::Retired9;
    check(
        ui.run(|editor| editor.set_startup_profile(legacy)),
        "legacy startup rejected",
    )?;
    tick().await?;
    check(
        picker.value() == "9" && picker.query_selector("option:disabled")?.is_some(),
        "legacy fallback not shown as a disabled selection",
    )?;
    for (index, tag) in [
        (0_i32, 0_u8),
        (1_i32, 1),
        (2_i32, 2),
        (3_i32, 3),
        (4_i32, 10),
        (0_i32, 0),
    ] {
        picker.set_value(&tag.to_string());
        if !picker.dispatch_event(&web_sys::Event::new("change")?)? {
            return Err("Browser test event was cancelled".into());
        }
        tick().await?;
        check(
            picker.length() == 5 && picker.selected_index() == index,
            "wrong startup order or legacy option still present",
        )?;
        check(
            ui.editor
                .with_untracked(|editor| editor.startup_profile().theme.wire_tag())
                == tag,
            "startup picker mapped a wire tag to the wrong theme",
        )?;
    }
    Ok(())
}

/// Check the mounted timing controls against the warning `settings` in `document`.
/// Returns the edited period for synchronized Blink or None for other patterns.
///
/// # Errors
/// Returns a browser error for missing elements or incorrect enablement.
fn warning_timing_inputs(
    document: &web_sys::Document,
    settings: super::LedSettings,
) -> Result<Option<u16>, JsValue> {
    use web_sys::{Event, HtmlInputElement};
    let kind = settings.warning.kind;
    let input = |key| {
        let id = Registry::dom_id(key, TargetOwner::Led(true));
        document
            .get_element_by_id(&id)
            .ok_or_else(|| JsValue::from_str(&id))?
            .dyn_into::<HtmlInputElement>()
            .map_err(JsValue::from)
    };
    let period = input(FieldKey::LedPeriod)?;
    let duty = input(FieldKey::LedOnPercent)?;
    check(
        period.disabled() != kind.uses_period() && duty.disabled() != kind.uses_on_percent(),
        "warning controls lost independent timing",
    )?;
    if kind != LedPatternKind::Blink || !settings.sync_warning_blink {
        return Ok(None);
    }
    let next = if settings.warning.period_ms == 600 { 700 } else { 600 };
    period.set_value(&next.to_string());
    check(period.dispatch_event(&Event::new("input")?)?, "period event canceled")?;
    Ok(Some(next))
}

/// Exercise the mounted `ui` through a tab cycle with invalid startup timing, then edit LED timing and pattern.
///
/// The same input and canvas must stay mounted. Neither tab changes nor a draft
/// may replace the accepted project. Undo restores the original indicator settings.
///
/// # Errors
///
/// Returns a DOM or assertion error if an element is absent, a control loses
/// its binding or the editor publishes an invalid value.
// CLIPPY-LOCAL W029 — Identity assertions retain mounted controls across render yields.
#[expect(
    clippy::future_not_send,
    reason = "Identity assertions retain mounted controls across render yields"
)]
async fn persistent_panel_cases(ui: &Ui) -> Result<(), JsValue> {
    use web_sys::{Event, HtmlElement, HtmlInputElement, HtmlSelectElement};

    let document = document()?;
    let element = |selector: &str| {
        document
            .query_selector(selector)?
            .ok_or_else(|| JsValue::from_str(selector))
    };
    let active = ui.workspace.with_untracked(WorkspaceState::active);
    let canvas = element("#studio-preview-dock canvas")?;
    let timing = "input[aria-label='Splash duration (ms)']";
    let input = element(timing)?.dyn_into::<HtmlInputElement>()?;
    let original = input.value();
    let profile = ui.editor.with_untracked(Editor::startup_profile);
    let key = ui.editor.with_untracked(Editor::accepted_config_key);
    input.set_value("10001");
    if !input.dispatch_event(&Event::new("input")?)? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    for workspace in Workspace::ALL {
        element(&format!("#studio-tab-{}", workspace.id()))?
            .dyn_into::<HtmlElement>()?
            .click();
        tick().await?;
        check(
            ui.workspace.with_untracked(WorkspaceState::active) == workspace
                && !element(&format!("#studio-panel-{}", workspace.id()))?.has_attribute("hidden"),
            "workspace did not follow its tab",
        )?;
        check(
            element(timing)?.is_same_node(Some(input.as_ref()))
                && input.value() == "10001"
                && element("#studio-preview-dock canvas")?.is_same_node(Some(canvas.as_ref())),
            "workspace navigation replaced the timing input or preview",
        )?;
    }
    workspaces::activate(ui, Workspace::Device);
    check(
        ui.snapshot_blocked()
            && ui.editor.with_untracked(Editor::accepted_config_key) == key
            && ui.editor.with_untracked(Editor::startup_profile) == profile,
        "invalid timing changed accepted settings or enabled export",
    )?;
    check(
        ui.run(|editor| editor.discard_startup_timing(editor.stamp())),
        "discard failed",
    )?;
    tick().await?;
    check(
        input.value() == original && !ui.snapshot_blocked(),
        "discard did not restore timing",
    )?;

    let normal = element("select[aria-label='Normal LED pattern']")?.dyn_into::<HtmlSelectElement>()?;
    let warning = element("select[aria-label='Warning LED pattern']")?.dyn_into::<HtmlSelectElement>()?;
    let initial_warning = warning.value();
    let initial_normal = normal.value();
    let current = || ui.editor.with_untracked(|editor| editor.preview().config().led);
    let initial_led = current();
    if let Some(next) = warning_timing_inputs(&document, initial_led)? {
        tick().await?;
        check(
            current().warning.period_ms == next && current().sync_warning_blink,
            "synchronized Blink blocked the popup-free period edit",
        )?;
        check(ui.run(Editor::undo), "warning timing undo failed")?;
        tick().await?;
        check(
            current() == initial_led,
            "warning timing undo changed the original settings",
        )?;
    }
    let (label, kind) = if initial_led.normal.kind == LedPatternKind::Off {
        ("Solid", LedPatternKind::Solid)
    } else {
        ("Off", LedPatternKind::Off)
    };
    normal.set_value(label);
    check(normal.dispatch_event(&Event::new("change")?)?, "LED change canceled")?;
    tick().await?;
    let mut expected = initial_led;
    expected.normal.kind = kind;
    check(
        current() == expected && warning.value() == initial_warning,
        "LED controls lost independent bindings",
    )?;
    check(ui.run(Editor::undo), "indicator undo failed")?;
    tick().await?;
    check(
        current() == initial_led && normal.value() == initial_normal,
        "indicator undo lost its binding",
    )?;
    workspaces::activate(ui, active);
    Ok(())
}

/// Changes `ui` orientation and checks the rendered occupancy grid after each edit; returns rejected-edit,
/// missing-table or DOM/assertion errors.
///
/// # Errors
/// Fail on rejected edits, missing layout elements or unexpected grid dimensions.
// CLIPPY-LOCAL W030 — Grid measurements await layout on the current document.
#[expect(
    clippy::future_not_send,
    reason = "Grid measurements await layout on the current document"
)]
async fn occupancy_cases(ui: &Ui) -> Result<(), JsValue> {
    let doc = document()?;
    for (orientation, grid) in [
        (Orientation::Portrait, "2 \u{d7} 4"),
        (Orientation::Landscape, "4 \u{d7} 2"),
    ] {
        check(
            ui.run(|editor| editor.apply(Edit::SetOrientation(orientation))),
            "orientation edit rejected",
        )?;
        tick().await?;
        let table = doc
            .query_selector("[aria-label='View occupancy']")?
            .ok_or_else(|| JsValue::from_str("occupancy table missing"))?;
        check(
            table.text_content().unwrap_or_default().contains(grid),
            "occupancy table reported wrong grid",
        )?;
    }
    Ok(())
}
