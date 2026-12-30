//! Actual DOM event wiring, including invalid drafts and synthetic fixture controls.
use wasm_bindgen::JsValue;

use super::browser_tests::{document, tick};
use super::{
    BleProfile,
    Editor,
    FieldKey,
    JsCast as _,
    Registry,
    TargetOwner,
    Ui,
    WithUntracked as _,
    Workspace,
    WorkspaceState,
    error_text,
};

/// Require `ok` to hold.
///
/// # Errors
/// Return a JavaScript error containing the supplied `message` on failure.
fn check(
    ok: bool,
    message: &str,
) -> Result<(), JsValue> {
    if ok { Ok(()) } else { Err(message.into()) }
}
/// Return the mounted element named `id`.
///
/// # Errors
/// Fail if the document or requested element is absent.
fn by_id(id: &str) -> Result<web_sys::Element, JsValue> {
    document()?
        .get_element_by_id(id)
        .ok_or_else(|| format!("missing {id}").into())
}
/// Clicks the mounted HTML element named `id`.
///
/// Return success when the mounted element was clicked.
///
/// # Errors
/// Reject absent or non-HTML elements.
fn click_id(id: &str) -> Result<(), JsValue> {
    by_id(id)?.dyn_into::<web_sys::HtmlElement>()?.click();
    Ok(())
}
/// Return the first button whose trimmed text equals `text`.
///
/// # Errors
/// Fail if lookup fails or the matching HTML button is missing.
fn button(text: &str) -> Result<web_sys::HtmlElement, JsValue> {
    let nodes = document()?.query_selector_all("button")?;
    for index in 0..nodes.length() {
        let node = nodes.item(index).ok_or("missing button node")?;
        if node.text_content().unwrap_or_default().trim() == text {
            return node.dyn_into::<web_sys::HtmlElement>().map_err(Into::into);
        }
    }
    Err(format!("missing button {text}").into())
}
/// Return the root-owned input for registry `key`.
///
/// # Errors
/// Reject missing controls and unexpected element types.
fn input(key: FieldKey) -> Result<web_sys::HtmlInputElement, JsValue> {
    by_id(&Registry::dom_id(key, TargetOwner::Root))?
        .dyn_into()
        .map_err(Into::into)
}
/// Types `value` into the enabled root input for `key`, blurs it and yields for rendering.
///
/// Return success when the enabled field processed input and blur.
///
/// # Errors
/// Propagate disabled control, DOM event and timer errors.
// CLIPPY-LOCAL W031 — The input fixture awaits a render on its owning document.
#[expect(
    clippy::future_not_send,
    reason = "The input fixture awaits a render on its owning document"
)]
async fn text(
    key: FieldKey,
    value: &str,
) -> Result<(), JsValue> {
    let input = input(key)?;
    check(!input.disabled(), "BLE repair field unexpectedly disabled")?;
    input.focus()?;
    input.set_value(value);
    if !input.dispatch_event(&web_sys::Event::new("input")?)? {
        return Err("Browser test event was cancelled".into());
    }
    input.blur()?;
    tick().await?;
    Ok(())
}
/// Selects `value` in the enabled root select for `key`, dispatches change and yields.
///
/// Return success when the enabled select processed its change event.
///
/// # Errors
/// Propagate lookup, disabled control, change event and timer failures.
// CLIPPY-LOCAL W032 — The select fixture awaits a render on its owning document.
#[expect(
    clippy::future_not_send,
    reason = "The select fixture awaits a render on its owning document"
)]
async fn choice(
    key: FieldKey,
    value: &str,
) -> Result<(), JsValue> {
    let select = by_id(&Registry::dom_id(key, TargetOwner::Root))?.dyn_into::<web_sys::HtmlSelectElement>()?;
    check(!select.disabled(), "BLE choice unexpectedly disabled")?;
    select.set_value(value);
    if !select.dispatch_event(&web_sys::Event::new("change")?)? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    Ok(())
}
/// Return the synthetic diagnostics text.
///
/// # Errors
/// Fail if the fixture panel or its text is missing.
fn fixture_text() -> Result<String, JsValue> {
    by_id("studio-ble-simulation")?
        .text_content()
        .ok_or_else(|| "missing BLE simulation text".into())
}
/// Clicks the enabled button matching `text` and yields for rendering.
///
/// Return success when the enabled button processed the click.
///
/// # Errors
/// Fail on a missing or disabled button or a failed render wait.
// CLIPPY-LOCAL W033 — The button fixture awaits a render on its owning document.
#[expect(
    clippy::future_not_send,
    reason = "The button fixture awaits a render on its owning document"
)]
async fn click(text: &str) -> Result<(), JsValue> {
    let button = button(text)?;
    check(!button.has_attribute("disabled"), &format!("button disabled: {text}"))?;
    button.click();
    tick().await?;
    Ok(())
}
/// Returns success when `element` has positive width inside the horizontal viewport, allowing one CSS pixel rounding.
///
/// # Errors
/// Reject missing viewport data, zero width and horizontal overflow beyond one pixel.
fn fits_viewport(element: &web_sys::Element) -> Result<(), JsValue> {
    let width = f64::from(
        document()?
            .document_element()
            .ok_or("missing root element")?
            .client_width(),
    );
    let bounds = element.get_bounding_client_rect();
    check(
        bounds.width() > 0.0 && bounds.left() >= 0.0 && bounds.right() <= width + 1.0,
        &format!(
            "BLE control exceeds viewport: {}..{} of {}",
            bounds.left(),
            bounds.right(),
            width
        ),
    )
}
/// Exercises mounted `ui` BLE repair, undo/redo, stale focus, synthetic replies and JSON gating.
///
/// Returns the first DOM/assertion error; mutates the test editor and synthetic fixture only, with no radio
/// or vehicle traffic.
///
/// # Errors
/// Return the first fixture, editor, timing or DOM failure.
// CLIPPY-LOCAL W034 — BLE fixture controls stay mounted across browser event turns.
#[expect(
    clippy::future_not_send,
    reason = "BLE fixture controls stay mounted across browser event turns"
)]
pub(super) async fn run(ui: &Ui) -> Result<(), JsValue> {
    click_id("studio-tab-device")?;
    tick().await?;
    fits_viewport(input(FieldKey::BleAddress)?.as_ref())?;
    let before = ui.editor.with_untracked(Editor::accepted_config_key);
    let enable = input(FieldKey::BleEnabled)?;
    enable.set_checked(true);
    if !enable.dispatch_event(&web_sys::Event::new("change")?)? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    check(
        ui.invalid() && ui.snapshot_blocked(),
        "zero peer enabled BLE or unlocked export",
    )?;
    check(
        ui.editor.with_untracked(Editor::accepted_config_key) == before,
        "invalid BLE changed accepted identity",
    )?;
    check(enable.checked(), "rejected enable selection not retained in DOM")?;
    check(
        document()?
            .query_selector(".error-navigation")?
            .is_some_and(|element| !element.has_attribute("hidden")),
        "BLE error navigation hidden",
    )?;
    text(FieldKey::BleAddress, "C1:02:03:04:05:06").await?;
    check(
        !ui.invalid() && !ui.snapshot_blocked(),
        "peer repair did not admit whole draft",
    )?;
    let bytes = ui.editor.with_untracked(Editor::export_binary).map_err(error_text)?;
    click("\u{21b6} Undo").await?;
    check(!enable.checked(), "Undo did not restore disabled BLE")?;
    click("\u{21b7} Redo").await?;
    check(
        ui.editor.with_untracked(Editor::export_binary).map_err(error_text)? == bytes,
        "Redo changed BLE bytes",
    )?;
    text(FieldKey::BleAddress, "broken").await?;
    text(FieldKey::BlePollGap, "999").await?;
    text(FieldKey::BleAddress, "C1:02:03:04:05:06").await?;
    check(
        ui.invalid() && ui.snapshot_blocked(),
        "MAC repair erased invalid timing",
    )?;
    text(FieldKey::BlePollGap, "20").await?;
    check(!ui.invalid(), "timing repair failed")?;
    text(FieldKey::BleAddress, "41:02:03:04:05:06").await?;
    choice(FieldKey::BleAddressKind, "RandomStatic").await?;
    check(ui.invalid(), "invalid random static address accepted")?;
    text(FieldKey::BleAddress, "C1:02:03:04:05:06").await?;
    check(!ui.invalid(), "static address repair failed")?;
    choice(FieldKey::BleProfile, "ObdLinkCx").await?;
    check(
        by_id("studio-panel-device")?
            .text_content()
            .ok_or("missing device panel text")?
            .contains("requires an encrypted link"),
        "CX security help absent",
    )?;
    choice(FieldKey::BleProfile, "TestPeer").await?;
    diagnostics_focus(ui).await?;
    protocol_responses().await?;
    click_id("studio-open-json")?;
    tick().await?;
    let area = by_id("studio-json-text")?.dyn_into::<web_sys::HtmlTextAreaElement>()?;
    area.set_value(&format!("{} ", area.value()));
    if !area.dispatch_event(&web_sys::Event::new("input")?)? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    check(
        ui.snapshot_blocked() && button("Connect synthetic peer")?.has_attribute("disabled"),
        "pending JSON leaves BLE fixture active",
    )?;
    click_id("studio-json-discard")?;
    tick().await?;
    check(
        !button("Connect synthetic peer")?.has_attribute("disabled"),
        "discarded JSON leaves BLE fixture blocked",
    )?;
    click_id("studio-tab-device")?;
    tick().await?;
    text(FieldKey::BlePollGap, "21").await?;
    check(
        fixture_text()?.contains("0 completed") && fixture_text()?.contains("reset for the accepted configuration"),
        "accepted edit did not reset BLE fixture",
    )?;
    click_id("studio-tab-build-flash")?;
    tick().await?;
    check_build_panel(ui)
}

/// Confirm the build guidance and preserved test profile in `ui`.
///
/// # Errors
/// Return a missing-panel, stale guidance or configuration mismatch error.
fn check_build_panel(ui: &Ui) -> Result<(), JsValue> {
    let build = by_id("studio-panel-build-flash")?
        .text_content()
        .ok_or("missing build panel text")?;
    check(
        build.contains("BLE prototype \u{b7} wireless adapter")
            && build.contains("Real MC+/CX profiles initialize and identify the adapter only"),
        "BLE build help drifted",
    )?;
    check(
        !build.contains("Longan CAN acquisition"),
        "old transport still selected in build label",
    )?;
    // All fixture state stays synthetic and separate from the accepted project.
    check(
        ui.editor.with_untracked(|editor| editor.preview().config().ble.profile) == BleProfile::TestPeer,
        "fixture changed configured profile",
    )?;
    Ok(())
}

/// Navigate from the mounted BLE panel in `ui` and check deferred focus.
///
/// Return success when both navigation and viewport checks pass.
///
/// # Errors
/// Report stale focus or a missing, disabled or off-screen fixture.
// CLIPPY-LOCAL W035 — Focus checks hold mounted elements across timer turns.
#[expect(
    clippy::future_not_send,
    reason = "Focus checks hold mounted elements across timer turns"
)]
async fn diagnostics_focus(ui: &Ui) -> Result<(), JsValue> {
    // A deferred shortcut must not steal focus after the user navigates away.
    button("Open synthetic BLE diagnostics")?.click();
    click_id("studio-tab-device")?;
    for _ in 0_i32..4_i32 {
        tick().await?;
    }
    check(
        document()?
            .active_element()
            .is_some_and(|element| element.id() == "studio-tab-device"),
        "stale BLE shortcut stole focus",
    )?;
    click("Open synthetic BLE diagnostics").await?;
    for _ in 0_i32..4_i32 {
        tick().await?;
    }
    let fixture = by_id("studio-ble-simulation")?;
    check(
        document()?
            .active_element()
            .is_some_and(|element| element.id() == fixture.id()),
        "BLE shortcut did not focus its diagnostics panel",
    )?;
    let top = fixture.get_bounding_client_rect().top();
    let height = web_sys::window()
        .ok_or("missing window")?
        .inner_height()?
        .as_f64()
        .ok_or("missing viewport height")?;
    check(
        top >= 0.0_f64 && top < height,
        "BLE shortcut left its panel outside the viewport",
    )?;
    check(
        ui.workspace.with_untracked(WorkspaceState::active) == Workspace::Diagnostics,
        "BLE diagnostics navigation failed",
    )?;
    fits_viewport(&by_id("studio-ble-simulation")?)?;
    Ok(())
}

/// Drive the synthetic test peer through initialization, stale replies and loss.
///
/// Return success when all expected events and state transitions are observed.
///
/// # Errors
/// Report missing controls and unexpected protocol or display state.
// CLIPPY-LOCAL W036 — Synthetic controls dispatch clicks on the mounting document.
#[expect(
    clippy::future_not_send,
    reason = "Synthetic controls dispatch clicks on the mounting document"
)]
async fn protocol_responses() -> Result<(), JsValue> {
    click("Connect synthetic peer").await?;
    check(
        fixture_text()?.contains("SyntheticReady") && fixture_text()?.contains("13 completed"),
        "shared initialization fixture failed",
    )?;
    click("Begin fixture reply").await?;
    click("Inject old epoch reply").await?;
    check(
        fixture_text()?.contains("Err(Epoch)") && fixture_text()?.contains("pending true"),
        "old epoch mutated current fixture",
    )?;
    click("Deliver fragmented reply").await?;
    check(
        fixture_text()?.contains("14 completed")
            && fixture_text()?.contains("pending false")
            && fixture_text()?.contains("last fixture response 3 ms"),
        "fragment fixture failed",
    )?;
    click("Begin fixture reply").await?;
    click("Inject notification loss").await?;
    check(
        fixture_text()?.contains("NotificationLoss")
            && fixture_text()?.contains("pending false")
            && fixture_text()?.contains("last fixture response unavailable"),
        "notification loss did not retire fixture",
    )?;
    click("Connect synthetic peer").await?;
    click("Begin fixture reply").await?;
    click("Expire response deadline").await?;
    check(fixture_text()?.contains("Timeout"), "deadline fixture failed")?;
    click("Connect synthetic peer").await?;
    click("Disconnect fixture").await?;
    check(
        fixture_text()?.contains("Disabled"),
        "disconnect fixture stayed connected",
    )?;
    click("Connect synthetic peer").await?;
    Ok(())
}
