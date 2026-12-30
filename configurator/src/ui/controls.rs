//! Shared control-map editing, protected simulator recovery and timing-canvas publication.
use dashboard_configurator::simulator::ControlSimulator;
use leptos::html;

use super::{
    AriaAttributes as _,
    ButtonId,
    Callback,
    Category,
    Choice,
    ClassAttribute as _,
    CollectView as _,
    ControlAction,
    ControlError,
    ControlMap,
    ControlPage,
    Edit,
    Editor,
    EditorError,
    ElementChild as _,
    FieldKey,
    FieldToken,
    For,
    Geometry,
    GetUntracked as _,
    GlobalAttributes as _,
    IntoAny as _,
    IntoView,
    JsCast as _,
    NodeRef,
    Notice,
    OnAttribute as _,
    RawField,
    Registry,
    RenderIssue,
    RotationAction,
    Signal,
    TargetOwner,
    TextField,
    Ui,
    With as _,
    WithUntracked as _,
    browser_warning,
    component,
    simulation,
    validate_controls,
    view,
};

/// Publishes RGBA `pixels` to `canvas` at `geometry` dimensions, returning allocation, context or draw
/// errors.
///
/// On resize, snapshots prior pixels before clearing dimensions and attempts restoration if publication
/// fails; restoration can itself fail silently. Successful canvas write is browser publication, not a
/// physical display completion.
///
/// # Errors
/// Return an error when browser pixel allocation, context lookup or drawing fails.
pub(super) fn write_timing_canvas(
    canvas: NodeRef<html::Canvas>,
    pixels: &[u8],
    geometry: Geometry,
) -> Result<(), RenderIssue> {
    let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
        wasm_bindgen::Clamped(pixels),
        u32::from(geometry.width()),
        u32::from(geometry.height()),
    )
    .map_err(|_allocation| RenderIssue::CanvasAllocation)?;
    let mounted_canvas = canvas.get_untracked().ok_or(RenderIssue::CanvasContext)?;
    let context = mounted_canvas
        .get_context("2d")
        .map_err(|_unavailable| RenderIssue::CanvasContext)?
        .ok_or(RenderIssue::CanvasContext)?
        .dyn_into::<web_sys::CanvasRenderingContext2d>()
        .map_err(|_unavailable| RenderIssue::CanvasContext)?;
    // Retain the previous complete image until browser publication succeeds.
    let old_size = (mounted_canvas.width(), mounted_canvas.height());
    let resized = old_size != (u32::from(geometry.width()), u32::from(geometry.height()));
    let previous = if resized {
        Some(
            context
                .get_image_data(0., 0., f64::from(old_size.0), f64::from(old_size.1))
                .map_err(|_allocation| RenderIssue::CanvasAllocation)?,
        )
    } else {
        None
    };
    if resized {
        mounted_canvas.set_width(u32::from(geometry.width()));
        mounted_canvas.set_height(u32::from(geometry.height()));
    }
    if context.put_image_data(&image, 0., 0.).is_err() {
        if let Some(prior_image) = previous {
            mounted_canvas.set_width(old_size.0);
            mounted_canvas.set_height(old_size.1);
            if context.put_image_data(&prior_image, 0., 0.).is_err() {
                browser_warning("Canvas rollback failed");
            }
        }
        return Err(RenderIssue::CanvasDraw);
    }
    Ok(())
}

/// Returns a legacy control anchor for physical `button` on `page`; `hold` selects
/// hold rather than tap. Reserved Y repair uses this anchor outside ordinary field lookup.
fn binding_id(
    page: ControlPage,
    button: ButtonId,
    hold: bool,
) -> String {
    format!(
        "control-{}-{}-{}",
        page.label().to_lowercase(),
        button.label().to_lowercase(),
        if hold { "hold" } else { "tap" }
    )
}

/// Returns the DOM anchor for `error`, using the route summary for missing navigation paths.
fn error_target(error: ControlError) -> String {
    match error {
        ControlError::HoldDuration => Registry::dom_id(FieldKey::ControlDuration, TargetOwner::Root),
        ControlError::ReservedRecovery { page } => binding_id(page, ButtonId::YGp15, true),
        ControlError::IncompatibleButton { page, button, hold } => {
            Registry::dom_id(
                if hold {
                    FieldKey::ControlHold
                } else {
                    FieldKey::ControlTap
                },
                TargetOwner::Button(page, button),
            )
        }
        ControlError::IncompatibleEncoderClick { page } => {
            Registry::dom_id(FieldKey::EncoderClick, TargetOwner::Encoder(page))
        }
        ControlError::IncompatibleEncoderRotation { page } => {
            Registry::dom_id(FieldKey::EncoderRotation, TargetOwner::Encoder(page))
        }
        ControlError::UnreachableScreen { page: _ } | ControlError::MissingViewNavigation => "control-routes".into(),
    }
}

/// Returns repair guidance for `error`, preserving onboard-only reachability and fixed Y recovery.
fn error_label(error: ControlError) -> String {
    match error {
        ControlError::HoldDuration => "Hold duration must be 400\u{2013}1500 ms.".into(),
        ControlError::ReservedRecovery { page } => {
            format!(
                "{}: Y hold must retain fixed recovery. Repair its stored binding below.",
                page.label()
            )
        }
        ControlError::IncompatibleButton { page, button, hold } => {
            format!(
                "{} {} {}: select an action compatible with this screen.",
                page.label(),
                button.label(),
                if hold { "hold" } else { "tap" }
            )
        }
        ControlError::IncompatibleEncoderClick { page } => {
            format!("{} encoder click: select a compatible action.", page.label())
        }
        ControlError::IncompatibleEncoderRotation { page } => {
            format!("{} encoder rotation: select a compatible action.", page.label())
        }
        ControlError::UnreachableScreen { page } => {
            format!(
                "Add onboard button navigation from Dashboard to {}. Encoder routes do not count.",
                page.label()
            )
        }
        ControlError::MissingViewNavigation => {
            "Keep a Dashboard button bound to Next view or Previous view. Encoder routes do not count.".into()
        }
    }
}

/// Return the binding for `page` from `slots` in Dashboard, Debug and Logs order.
fn page_slot<Slot>(
    page: ControlPage,
    slots: [Slot; ControlPage::ALL.len()],
) -> Slot {
    let [dashboard, debug, logs] = slots;
    match page {
        ControlPage::Dashboard => dashboard,
        ControlPage::Debug => debug,
        ControlPage::Logs => logs,
    }
}

/// Return the entry for physical `button` in `slots`, independent of display orientation.
pub(super) fn button_slot<Slot>(
    button: ButtonId,
    slots: [Slot; ButtonId::ALL.len()],
) -> Slot {
    let [button_a, button_b, button_x, button_y] = slots;
    match button {
        ButtonId::AGp12 => button_a,
        ButtonId::BGp13 => button_b,
        ButtonId::XGp14 => button_x,
        ButtonId::YGp15 => button_y,
    }
}

#[cfg(feature = "browser-tests")]
/// Confirm the UI selectors follow the shared serialized array orders.
///
/// # Errors
/// Return the first binding or simulator channel with a mismatched slot.
pub(super) fn check_slot_order() -> Result<(), wasm_bindgen::JsValue> {
    use dashboard_core::samples::SensorId;

    use super::Channel;
    for page in ControlPage::ALL {
        if page_slot(page, ControlPage::ALL) != page || ControlPage::ALL.get(page.index()) != Some(&page) {
            return Err("control page binding order mismatch".into());
        }
    }
    for button in ButtonId::ALL {
        if button_slot(button, ButtonId::ALL) != button || ButtonId::ALL.get(button.index()) != Some(&button) {
            return Err("button binding order mismatch".into());
        }
    }
    for channel in Channel::ALL {
        if simulation::channel_slot(channel, Channel::ALL) != channel
            || Channel::ALL.get(channel.index()) != Some(&channel)
            || simulation::channel_slot(channel, SensorId::ALL) != SensorId::from_channel(channel)
        {
            return Err("source, simulator or sensor metadata order mismatch".into());
        }
    }
    Ok(())
}

/// Applies `change` to `ui`'s editing control map and submits it with captured `token`.
/// Shared validation retains rejected drafts; stale callbacks cannot publish accepted state.
fn change_map(
    ui: &Ui,
    token: FieldToken,
    change: impl FnOnce(&mut ControlMap),
) {
    ui.confirm_feedback(ui.run_quiet(move |editor| {
        let mut map = editor.editing_config().controls;
        change(&mut map);
        editor.apply_if_current(token, Edit::SetControls(map))
    }));
}

/// Cancels `ui`'s playback callbacks, invokes the persistent protected recovery path
/// and records Dashboard/Full feedback. Palette and visible Y hold share this operation.
pub(super) fn recover(ui: &Ui) {
    simulation::cancel(ui);
    ui.simulate(ControlSimulator::recover);
    ui.event(&Notice::info(
        Category::Simulation,
        "simulation.recovered",
        None,
        "Protected recovery: Dashboard Full",
    ));
}

/// Private `DeviceControls` builder and its mount call.
// CLIPPY-LOCAL V201 — DeviceControls has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "DeviceControls has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V202 — TypedBuilder emits an uninhabited missing-prop marker for DeviceControls.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for DeviceControls"
)]
// CLIPPY-LOCAL V203 — Leptos rebinds the DeviceControls props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the DeviceControls props while unpacking the generated builder"
)]
mod device_controls_view {
    use super::*;
    /// Returns `ui`'s per-screen button/encoder mapping editor with ordinary hold bounds,
    /// onboard reachability diagnostics and a fixed Y recovery repair path. Mapping changes
    /// use shared validation and do not send physical input to hardware.
    #[component]
    fn DeviceControls(
        /// Shared control-map editor and synthetic input simulation owner.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V198 — RotationPicker has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "RotationPicker has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V199 — TypedBuilder emits an uninhabited missing-prop marker for RotationPicker.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for RotationPicker"
        )]
        // CLIPPY-LOCAL V200 — Leptos rebinds the RotationPicker props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the RotationPicker props while unpacking the generated builder"
        )]
        {
            /// Returns `ui`'s encoder rotation picker for `page`; incompatible imported values
            /// remain inspectable while shared validation governs every replacement.
            #[component]
            fn RotationPicker(
                /// Shared control-map editor and synthetic input simulation owner.
                ui: Ui,
                /// Control page whose clockwise/counterclockwise binding pair is edited.
                page: ControlPage,
            ) -> impl IntoView {
                let action = move || {
                    ui.editor
                        .with(|editor| page_slot(page, editor.editing_config().controls.screens).encoder_rotation)
                };
                view! {
                    <For each=move ||vec![if action().allowed_on(page) {"compatible".to_owned()} else {format!("{:?}",action())}] key=|action_key|action_key.clone() children=move |_| {
                        let mut options:Vec<_>=RotationAction::ALL.into_iter().filter(|candidate|candidate.allowed_on(page)).map(|candidate|(format!("{candidate:?}"),candidate.label().to_owned())).collect();
                        if !action().allowed_on(page) {let rejected=action();options.push((format!("{rejected:?}"),format!("INVALID: {}",rejected.label())));}
                        view! {
                            <Choice ui repair_invalid_draft=true label="Encoder rotation" id=Registry::dom_id(FieldKey::EncoderRotation,TargetOwner::Encoder(page))
                                accessible_label=format!("{} encoder rotation",page.label())
                                value=Signal::derive(move ||format!("{:?}",action())) options
                                on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                                    if let Some(selected_rotation)=RotationAction::ALL.into_iter().find(|current_action|format!("{current_action:?}")==value){change_map(&ui,token,move |map|page_slot(page,map.screens.each_mut()).encoder_rotation=selected_rotation);}
                                })/>
                        }
                    }/>
                }
            }

            // CLIPPY-LOCAL V195 — ActionPicker has both inherent and Leptos trait builder methods.
            #[expect(
                clippy::same_name_method,
                reason = "ActionPicker has both inherent and Leptos trait builder methods"
            )]
            // CLIPPY-LOCAL V196 — TypedBuilder emits an uninhabited missing-prop marker for ActionPicker.
            #[expect(
                clippy::empty_enums,
                reason = "TypedBuilder emits an uninhabited missing-prop marker for ActionPicker"
            )]
            // CLIPPY-LOCAL V197 — Leptos rebinds the ActionPicker props while unpacking the generated builder.
            #[expect(
                clippy::shadow_reuse,
                reason = "Leptos rebinds the ActionPicker props while unpacking the generated builder"
            )]
            {
                /// Returns a repairable action picker in `ui` for `page` and optional physical `button`.
                /// With no button it edits encoder click; otherwise `hold` selects tap/ordinary hold.
                /// Incompatible imported actions remain visible as INVALID options until repaired.
                #[component]
                fn ActionPicker(
                    /// Shared control-map editor and synthetic input simulation owner.
                    ui: Ui,
                    /// Control page whose button or encoder-click binding is edited.
                    page: ControlPage,
                    /// Physical button, or None for the encoder click binding.
                    button: Option<ButtonId>,
                    /// Select ordinary hold when a button exists; false selects tap.
                    #[prop(default = false)]
                    hold: bool,
                ) -> impl IntoView {
                    let action = move || {
                        ui.editor.with(|editor| {
                            let screen = page_slot(page, editor.editing_config().controls.screens);
                            button.map_or(screen.encoder_click, |current_button| {
                                if hold {
                                    button_slot(current_button, screen.buttons).hold
                                } else {
                                    button_slot(current_button, screen.buttons).tap
                                }
                            })
                        })
                    };
                    // Rebuild the menu only when a rejected imported action changes compatibility.
                    // Retain that value as a visibly invalid choice so the candidate remains inspectable.
                    view! {
                        <For each=move || vec![if action().allowed_on(page) {"compatible".to_owned()} else {format!("{:?}",action())}] key=|menu_key| menu_key.clone() children=move |_| {
                            let mut options: Vec<_> = ControlAction::ALL.into_iter().filter(|candidate| candidate.allowed_on(page))
                                .map(|candidate| (format!("{candidate:?}"), candidate.label().to_owned())).collect();
                            if !action().allowed_on(page) {
                                let rejected = action();
                                options.push((format!("{rejected:?}"), format!("INVALID: {}", rejected.label())));
                            }
                            view! {
                                <Choice ui repair_invalid_draft=true
                                    accessible_label=button.map_or_else(||format!("{} encoder click",page.label()),|selected_button|format!("{} {} {}",page.label(),selected_button.label(),if hold{"hold"}else{"tap"}))
                                    id=button.map_or_else(||Registry::dom_id(FieldKey::EncoderClick,TargetOwner::Encoder(page)), |current_button|Registry::dom_id(if hold{FieldKey::ControlHold}else{FieldKey::ControlTap},TargetOwner::Button(page,current_button)))
                                    label=if button.is_none() { "Encoder click" } else if hold { "Hold" } else { "Tap" }
                                    value=Signal::derive(move ||format!("{:?}",action())) options
                                    on_change=Callback::new(move |(token,value): (FieldToken,String)| {
                                        if let Some(selected_action)=ControlAction::ALL.into_iter().find(|current_action| format!("{current_action:?}")==value) {
                                            change_map(&ui,token,move |map| {
                                                let screen=page_slot(page,map.screens.each_mut());
                                                if let Some(mapped_button)=button {
                                                    if hold {button_slot(mapped_button,screen.buttons.each_mut()).hold=selected_action;} else {button_slot(mapped_button,screen.buttons.each_mut()).tap=selected_action;}
                                                } else {screen.encoder_click=selected_action;}
                                            });
                                        }
                                    })/>
                            }
                        }/>
                    }
                }

                // CLIPPY-LOCAL V018 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for DeviceControls (5 tags)"
                )]
                {
                    view! {
                            <section class="device-controls" aria-label="Device controls">
                                <h2>"Device controls"</h2>
                                <p>"Map onboard buttons for each screen. Keep button routes to Debug, Logs and every dashboard view, even when an encoder is installed."</p>
                                <TextField ui field=RawField::ControlHoldMilliseconds id=Registry::dom_id(FieldKey::ControlDuration,TargetOwner::Root) label="Ordinary hold duration" hint="400\u{2013}1500 ms \u{b7} Y recovery is always 2000 ms"/>
                                <div role="alert" class="control-error">{move || ui.editor.with(|editor| {
                                    if matches!(editor.draft_error(),Some(EditorError::Parse(RawField::ControlHoldMilliseconds))) {
                                        return {
                    // CLIPPY-LOCAL V019 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (1 tag)")]
                    { view!{<a href="#studio-field-root-controlduration">"Hold duration: enter a complete number."</a>} }
                    }.into_any();
                                    }
                                    let map=editor.diagnostic().map_or_else(|| editor.editing_config().controls, |draft|draft.config.controls);
                                    validate_controls(&map).err().map(|error| {
                    // CLIPPY-LOCAL V020 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (1 tag)")]
                    { view! {
                                        <a href=format!("#{}",error_target(error))>{error_label(error)}</a>
                                    } }
                    }).into_any()
                                })}</div>
                                <div id="control-routes" tabindex="-1" class="control-routes">
                                    <strong>"Onboard fallback routes"</strong>
                                    <ul>{move || ui.editor.with(|editor| ControlPage::ALL.into_iter().map(|page| {
                                        let screen=page_slot(page,editor.editing_config().controls.screens);
                                        let routes=ButtonId::ALL.into_iter().flat_map(|button| {
                                            let binding=button_slot(button,screen.buttons);
                                            [(false,binding.tap),(true,binding.hold)].into_iter()
                                                .filter(move |entry|entry.1.destination(page).is_some() || matches!(entry.1,ControlAction::NextView|ControlAction::PreviousView))
                                                .map(move |(hold,action)|format!("{} {} → {}",button.label(),if hold{"hold"}else{"tap"},action.label()))
                                        }).collect::<Vec<_>>().join(" \u{b7} ");
                                        // CLIPPY-LOCAL V021 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (1 tag)")]
                    { view!{<li>{format!("{}: {} · Y hold → Dashboard / Full",page.label(),if routes.is_empty(){"no configurable routes"}else{&routes})}</li>} }
                                    }).collect_view())}</ul>
                                </div>
                                <div class="control-pages">{ControlPage::ALL.into_iter().map(|page| {
                    // CLIPPY-LOCAL V022 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (3 tags)")]
                    { view! {
                                    <fieldset class="control-page"><legend>{page.label()}</legend>
                                        {ButtonId::ALL.into_iter().map(move |button| {
                    // CLIPPY-LOCAL V023 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (2 tags)")]
                    { view! {
                                            <div class="control-binding"><strong class="keycap">{button.label()}</strong>
                                                <ActionPicker ui page button=Some(button)/>
                                                {if button==ButtonId::YGp15 {{
                    // CLIPPY-LOCAL V024 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DeviceControls (2 tags)")]
                    { view!{
                                                    <div class="locked-recovery" id=binding_id(page,button,true) tabindex="-1">
                                                        <b>"Hold · locked recovery"</b><small>"2 seconds → Dashboard · last view · Full brightness"</small>
                                                        <button hidden=move || ui.editor.with(|editor|button_slot(button,page_slot(page,editor.editing_config().controls.screens).buttons).hold==ControlAction::None)
                                                            on:click=move |_| {let token=ui.editor.with_untracked(Editor::field_token);change_map(&ui,token,move |map|button_slot(button,page_slot(page,map.screens.each_mut()).buttons.each_mut()).hold=ControlAction::None);}>
                                                            "Repair reserved Y hold"
                                                        </button>
                                                    </div>
                                                } }
                    }.into_any()} else {view!{<ActionPicker ui page button=Some(button) hold=true/>}.into_any()}}
                                            </div>
                                        } }
                    }).collect_view()}
                                        <div class="control-encoder">
                                            <RotationPicker ui page/>
                                            <ActionPicker ui page button=None/>
                                        </div>
                                        <p class="recovery-note">"Y hold always wakes Full, returns to Dashboard and cancels pending shutdown. Encoder bindings cannot replace onboard fallback routes."</p>
                                    </fieldset>
                                } }
                    }).collect_view()}</div>

                            </section>
                        }
                }
            }
        }
    }

    /// Return the `DeviceControls` view with `ui` bound to this mount.
    pub(in super::super) fn device_controls(ui: &Ui) -> impl IntoView + use<> {
        view! { <DeviceControls ui=*ui/> }
    }
}
pub(super) use self::device_controls_view::device_controls;

/// Return the `SimulationControls` view with `ui` bound to this mount.
pub(super) fn simulation_controls(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V204 — SimulationControls has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "SimulationControls has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V205 — TypedBuilder emits an uninhabited missing-prop marker for SimulationControls.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for SimulationControls"
    )]
    // CLIPPY-LOCAL V206 — Leptos rebinds the SimulationControls props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the SimulationControls props while unpacking the generated builder"
    )]
    {
        /// Returns the persistent simulation control panel owned by `ui`.
        #[component]
        fn SimulationControls(
            /// Shared control-map editor and synthetic input simulation owner.
            ui: Ui
        ) -> impl IntoView {
            view! { {simulation::panel(&ui)} }
        }

        view! { <SimulationControls ui=*ui/> }
    }
}
