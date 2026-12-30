//! Configuration shares the normal transactional editor and field navigation.
use dashboard_core::ble::session::Error as SessionError;

use super::{
    BLE_CONNECT_TIMEOUT_MAX_MS,
    BLE_CONNECT_TIMEOUT_MIN_MS,
    BLE_POLL_GAP_MAX_MS,
    BLE_POLL_GAP_MIN_MS,
    BLE_RESPONSE_TIMEOUT_MAX_MS,
    BLE_RESPONSE_TIMEOUT_MIN_MS,
    BleAddressKind,
    BleField,
    BleProfile,
    BleSettings,
    Callback,
    Category,
    Choice,
    ClassAttribute as _,
    Edit,
    Editor,
    Effect,
    ElementChild as _,
    FieldKey,
    FieldToken,
    Get as _,
    GetValue as _,
    GlobalAttributes as _,
    GroupId,
    IntoView,
    Notice,
    OnAttribute as _,
    RawField,
    Registry,
    RwSignal,
    Set as _,
    SetValue as _,
    Signal,
    StoredValue,
    TargetOwner,
    TextField,
    Toggle,
    Ui,
    Update as _,
    With as _,
    WithUntracked as _,
    Workspace,
    choices,
    command_palette,
    component,
    on_cleanup,
    view,
    workspaces,
};
/// Copies current BLE settings from `ui`, applies private mutation `mutate`, and submits them using captured
/// `token`.
///
/// Reducer handles stale/invalid results; rejected values remain repairable under ordinary editor
/// transaction rules.
fn change(
    ui: &Ui,
    token: FieldToken,
    mutate: impl FnOnce(&mut BleSettings),
) {
    let mut settings = ui.editor.with_untracked(|editor| editor.editing_config().ble);
    mutate(&mut settings);
    ui.typed(token, Edit::SetBle(settings));
}

/// Return the `BlePanel` view with `ui` bound to this mount.
pub(super) fn ble_panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V177 — BlePanel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "BlePanel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V178 — TypedBuilder emits an uninhabited missing-prop marker for BlePanel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for BlePanel"
    )]
    // CLIPPY-LOCAL V179 — Leptos rebinds the BlePanel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the BlePanel props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns BLE configuration controls for `ui`, sharing candidate inspection/raw repair and token-bound
        /// mutations. Copy distinguishes adapter initialization from ECU qualification and browser fixtures from
        /// physical link observations.
        fn BlePanel(
            /// Shared BLE settings, draft admission and synthetic diagnostics owner.
            ui: Ui
        ) -> impl IntoView {
            let settings = move || {
                ui.editor
                    .with(|editor| Registry::with_candidate(editor, |candidate_config| candidate_config.ble))
            };
            // CLIPPY-LOCAL V006 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for BlePanel (9 tags)"
            )]
            {
                view! {
                    <div class="settings-content"><div class="settings-copy">
                        <h3>"USB power. Bluetooth data."</h3>
                        <p>"Keep the Pico 2 W, PIM715 display and encoder. The BLE prototype replaces the wired Longan connection. USB supplies the dashboard; switching USB off does not switch off an OBD adapter."</p>
                        <p class="hint">"MC+ and CX profiles currently initialize and identify the adapter only. ECU polling remains blocked until the exact ECU and diagnostic route are qualified. Selecting a profile does not establish hardware compatibility."</p>
                        <p class="hint">"Test peer uses a dedicated synthetic GATT service and never sends vehicle requests. Browser preview and simulation use synthetic data; they cannot report a real BLE connection."</p>
                        <button on:click=move |_|{workspaces::open(&ui,Workspace::Diagnostics,GroupId::Simulation);command_palette::focus_region(&ui,Workspace::Diagnostics,"studio-ble-simulation");}>"Open synthetic BLE diagnostics"</button>
                        <p role="status" class="hint">"Physical BLE status: unavailable in Studio. Inspect the Pico diagnostics during an authorized device trial."</p>
                        <p class="hint">{move || if settings().profile == BleProfile::ObdLinkCx {"OBDLink CX requires an encrypted link. Prototype bonds are volatile: re-pair after reboot. No PIN or bond key is stored in this project."} else {"Peer selection is explicit. Automatic discovery and rotating private addresses are unsupported in this prototype. No PIN or bond key is stored in this project."}}</p>
                    </div><div class="settings-form">
                        <Toggle ui repair_invalid_draft=true label="Enable BLE prototype" id=Registry::dom_id(FieldKey::BleEnabled,TargetOwner::Root) value=Signal::derive(move ||settings().enabled) on_change=Callback::new(move |(token,value)|change(&ui,token,|current_settings|current_settings.enabled=value))/>
                        <Choice ui repair_invalid_draft=true label="BLE profile" id=Registry::dom_id(FieldKey::BleProfile,TargetOwner::Root) value=Signal::derive(move ||format!("{:?}",settings().profile)) options=choices(&[("VlinkerMcPlus","vLinker MC+ \u{b7} adapter identity only"),("ObdLinkCx","OBDLink CX \u{b7} encrypted, identity only"),("TestPeer","Synthetic test peer \u{b7} no car traffic")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|change(&ui,token,|current_settings|current_settings.profile=match value.as_str(){"ObdLinkCx"=>BleProfile::ObdLinkCx,"TestPeer"=>BleProfile::TestPeer,_=>BleProfile::VlinkerMcPlus}))/>
                        <TextField ui field=RawField::Ble(BleField::Address) label="BLE peer address" hint="Six hexadecimal pairs in display order, e.g. C1:02:03:04:05:06. Use the actual peer address. All zero is allowed only while disabled."/>
                        <Choice ui repair_invalid_draft=true label="BLE address kind" id=Registry::dom_id(FieldKey::BleAddressKind,TargetOwner::Root) value=Signal::derive(move ||format!("{:?}",settings().peer.kind)) options=choices(&[("Public","Public"),("RandomStatic","Random static")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|change(&ui,token,|current_settings|current_settings.peer.kind=if value=="RandomStatic"{BleAddressKind::RandomStatic}else{BleAddressKind::Public}))/>
                        <Toggle ui repair_invalid_draft=true label="Reconnect automatically" id=Registry::dom_id(FieldKey::BleReconnect,TargetOwner::Root) value=Signal::derive(move ||settings().auto_reconnect) on_change=Callback::new(move |(token,value)|change(&ui,token,|current_settings|current_settings.auto_reconnect=value))/>
                        <fieldset><legend>"Advanced connection timing"</legend>
                            <TextField ui field=RawField::Ble(BleField::ConnectTimeout) label="Connection timeout (ms)" hint="See the shared bounds below."/><p class="hint">{format!("{BLE_CONNECT_TIMEOUT_MIN_MS}–{BLE_CONNECT_TIMEOUT_MAX_MS}; connection attempt deadline")}</p>
                            <TextField ui field=RawField::Ble(BleField::ResponseTimeout) label="Response timeout (ms)" hint="See the shared bounds below."/><p class="hint">{format!("{BLE_RESPONSE_TIMEOUT_MIN_MS}–{BLE_RESPONSE_TIMEOUT_MAX_MS}; whole response deadline, including fragments")}</p>
                            <TextField ui field=RawField::Ble(BleField::PollGap) label="Minimum command gap (ms)" hint="See the shared bounds below."/><p class="hint">{format!("{BLE_POLL_GAP_MIN_MS}–{BLE_POLL_GAP_MAX_MS}; minimum spacing, not a requested sensor sample rate")}</p>
                            <p class="hint">"Inactive settings remain stored and validated. A shorter gap cannot override source qualification, freshness limits or an outstanding response."</p>
                        </fieldset>
                    </div></div>
                }
            }
        }

        view! { <BlePanel ui=*ui/> }
    }
}

/// Private `BleSimulationPanel` builder and its mount call.
// CLIPPY-LOCAL V180 — BleSimulationPanel has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "BleSimulationPanel has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V181 — TypedBuilder emits an uninhabited missing-prop marker for BleSimulationPanel.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for BleSimulationPanel"
)]
// CLIPPY-LOCAL V182 — Leptos rebinds the BleSimulationPanel props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the BleSimulationPanel props while unpacking the generated builder"
)]
mod ble_simulation_panel_view {
    use super::*;
    #[component]
    /// Returns explicit synthetic protocol actions for `ui`, restarting the fixture when accepted configuration lineage
    /// changes. Invalid/pending/disabled state blocks actions; results are bounded local simulation notices, never
    /// browser Bluetooth or ECU traffic.
    fn BleSimulationPanel(
        /// Shared BLE settings, draft admission and synthetic diagnostics owner.
        ui: Ui
    ) -> impl IntoView {
        use dashboard_configurator::ble_simulator::BleSimulator;
        let sim = RwSignal::new_local(
            ui.editor
                .with_untracked(|editor| BleSimulator::new(editor.preview().config().ble)),
        );
        let key = StoredValue::new(ui.editor.with_untracked(Editor::accepted_config_key));
        let notice = RwSignal::new(
            "Enable BLE and select an explicit peer in Device to exercise this synthetic model.".to_owned(),
        );
        let effect = Effect::new(move |_| {
            ui.editor.with(|editor| {
                if key.get_value() != editor.accepted_config_key() {
                    key.set_value(editor.accepted_config_key());
                    sim.set(BleSimulator::new(editor.preview().config().ble));
                    notice.set("Synthetic BLE session reset for the accepted configuration.".into());
                }
            });
        });
        on_cleanup(move || effect.stop());
        let blocked = move || {
            ui.invalid()
                || ui
                    .editor
                    .with(|editor| editor.has_pending_json() || !editor.preview().config().ble.enabled)
        };
        let act = move |action: fn(&mut BleSimulator) -> Result<(), SessionError>| {
            if blocked() || key.get_value() != ui.editor.with_untracked(Editor::accepted_config_key) {
                return;
            }
            sim.update(|simulator| {
                let result = action(simulator);
                let snapshot = simulator.snapshot();
                let message = format!(
                    "Synthetic BLE: {:?}; epoch {}; elapsed {} ms; {:?}",
                    snapshot.state,
                    snapshot.epoch,
                    simulator.now_ms(),
                    result
                );
                notice.set(message.clone());
                ui.event(&Notice::info(Category::Simulation, "simulation.ble", None, message));
            });
        };
        // CLIPPY-LOCAL V007 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for BleSimulationPanel (11 tag)"
        )]
        {
            view! { <fieldset id="studio-ble-simulation" tabindex="-1"><legend>"Synthetic BLE protocol diagnostics"</legend>
                <p class="hint">"No browser Bluetooth connection is opened. These explicit fixture actions exercise the shared firmware parser, deadlines and epoch checks. Fixture milliseconds are simulated, not measured radio performance. MC+/CX fixture success does not prove pairing or device compatibility."</p>
                <p role="status">{move ||notice.get()}</p>
                <p>{move ||sim.with(|simulator|{
                    let snapshot=simulator.snapshot();
                    let latency=snapshot.last_latency_ms.map_or_else(||"unavailable".to_owned(),|ms|format!("{ms} ms"));
                    format!("SYNTHETIC · {:?} · {} completed · {} lost notifications · last fixture response {} · pending {}",snapshot.state,snapshot.completed_transactions,snapshot.lost_notifications,latency,simulator.busy())
                })}</p>
                <div class="button-row">
                    <button disabled=blocked on:click=move |_|act(BleSimulator::connect)>"Connect synthetic peer"</button>
                    <button disabled=move ||blocked() ||sim.with(|simulator|!simulator.connected() ||simulator.busy()) on:click=move |_|act(BleSimulator::begin_reply)>"Begin fixture reply"</button>
                    <button disabled=move ||blocked() ||!sim.with(BleSimulator::busy) on:click=move |_|act(BleSimulator::complete_fragmented)>"Deliver fragmented reply"</button>
                    <button disabled=move ||blocked() ||!sim.with(BleSimulator::busy) on:click=move |_|act(BleSimulator::lose_notification)>"Inject notification loss"</button>
                    <button disabled=move ||blocked() ||!sim.with(BleSimulator::busy) on:click=move |_|act(BleSimulator::expire_reply)>"Expire response deadline"</button>
                    <button disabled=move ||blocked() ||!sim.with(BleSimulator::busy) on:click=move |_|act(BleSimulator::stale_reply)>"Inject old epoch reply"</button>
                    <button disabled=move ||blocked() ||!sim.with(BleSimulator::connected) on:click=move |_|act(|simulator|{simulator.disconnect();Ok(())})>"Disconnect fixture"</button>
                </div>
                <p class="hint">"After a fault, reconnect creates a new epoch and repeats initialization. No fixture samples are published as vehicle measurements. Automatic radio reconnect and encryption require separate device testing."</p>
            </fieldset> }
        }
    }

    /// Return the `BleSimulationPanel` view with `ui` bound to this mount.
    pub(in super::super) fn ble_simulation_panel(ui: &Ui) -> impl IntoView + use<> {
        view! { <BleSimulationPanel ui=*ui/> }
    }
}
pub(super) use self::ble_simulation_panel_view::ble_simulation_panel;
