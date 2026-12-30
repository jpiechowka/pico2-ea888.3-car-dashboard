//! Explicit selection and board confirmation; inspection never confirms capacity.
use dashboard_helper_protocol::DeviceStatus;

use super::{
    Action,
    AriaAttributes as _,
    ClassAttribute as _,
    CollectView as _,
    ElementChild as _,
    IntoView,
    OnAttribute as _,
    PropAttribute as _,
    SetValue as _,
    Ui,
    Update as _,
    With as _,
    component,
    event_target_checked,
    operation_unavailable,
    send,
    view,
};

/// Private `Panel` builder and its mount call.
// CLIPPY-LOCAL V219 — Panel has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Panel has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V220 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
)]
// CLIPPY-LOCAL V221 — Leptos rebinds the Panel props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Panel props while unpacking the generated builder"
)]
mod panel_view {
    use super::*;
    /// Returns device selection/inspection and explicit board confirmation for `ui`.
    /// Only descriptor-only candidates offer inspection; confirmation requires a complete
    /// current report and records the user's genuine-Pico-2-W assertion, not measured capacity.
    /// No enumeration, inspection or flashing starts merely by rendering the panel.
    #[component]
    fn Panel(
        /// Shared helper device observations and explicit physical-board confirmation state.
        ui: Ui
    ) -> impl IntoView {
        let state = ui.helper;
        view! {
                {move ||state.view.with(|panel|panel.devices.clone()).map(|report|{
        // CLIPPY-LOCAL V046 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (3 tags)")]
        { view! {
                    <details class="build-disclosure" open><summary>{format!("BOOTSEL candidates · {}",report.devices.len())}</summary>
                        <p>{report.reason.as_str().to_owned()}</p>
                        <p>"Hold BOOTSEL while connecting your Pico 2 W, then choose Find BOOTSEL devices. Inspection reads chip and security information. It does not write firmware or establish the flash capacity."</p>
                        {report.devices.iter().map(|device| {
                            let selected=device.clone();
                            let unsupported=device.status!=DeviceStatus::DescriptorOnly;
                            // CLIPPY-LOCAL V047 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (6 tags)")]
        { view! {<div class="helper-device"><strong>{device.product.as_ref().map_or("RP2350 BOOTSEL",|device_kind|device_kind.as_str()).to_owned()}</strong>
                                <span>{format!("{:04x}:{:04x} · {:?}",device.vid,device.pid,device.status)}</span>
                                <p>{device.reason.as_str().to_owned()}</p>
                                <small>{format!("Serial: {}",device.serial.as_ref().map_or("unavailable",|serial|serial.as_str()))}</small>
                                <button disabled=move ||unsupported||operation_unavailable(&ui) on:click=move |_| {
                                    let mut result=Ok(());state.device.update(|selection|result=selection.select(selected.clone()));
                                    if let Err(message)=result {state.view.update(|panel|panel.message=message.into());return;}
                                    state.inspecting.set_value(true);send(&ui,Action::Inspect);
                                }>"Inspect this device"</button>
                            </div>} }
                        }).collect_view()}
                    </details>
                } }
        })}
                {move ||state.device.with(|device|device.inspection().cloned()).map(|report|{
        // CLIPPY-LOCAL V048 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (6 tags)")]
        { view! {
                    <section class="helper-inspection" aria-label="Selected device inspection">
                        <div class="helper-status"><strong>"Selected device"</strong><span class="chip">{if report.complete{"INSPECTED"}else{"INSPECTION FAILED"}}</span></div>
                        <p>{report.reason.as_str().to_owned()}</p>
                        {report.facts.map(|facts|{
        // CLIPPY-LOCAL V049 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (4 tags)")]
        { view! {<dl class="build-toolchain"><dt>"Chip"</dt><dd>{format!("RP2350 {} · {}",facts.revision.as_str(),facts.available_cpus.as_str())}</dd>
                            <dt>"Identity"</dt><dd><code>{facts.chip_id.as_str().to_owned()}</code></dd>
                            <dt>"Security"</dt><dd>"Secure boot off · debug access enabled"</dd>
                            <dt>"Flash capacity"</dt><dd>"Unverified"<small>"A tool estimate cannot establish installed flash capacity."</small></dd></dl>} }
        })}
                        <label class="build-toggle helper-confirmation"><input type="checkbox" disabled=move ||operation_unavailable(&ui)||!state.device.with(|device|device.inspection().is_some_and(|acknowledgement|acknowledgement.complete))
                            prop:checked=move ||state.device.with(|device|device.acknowledgement().is_some()) on:change=move |event| {
                                let mut result=Ok(());state.device.update(|device|result=device.acknowledge(event_target_checked(&event)));
                                if let Err(message)=result {state.view.update(|panel|panel.message=message.into());}
                            }/><span>"I confirm this selected device is a genuine Raspberry Pi Pico 2 W with manufacturer-specified 4 MB flash."</span></label>
                        <small class="build-note">"This is your confirmation, not a measurement. Scanning, reconnecting or inspecting again clears it. Firmware keeps the existing 2 MiB layout and settings protection."</small>
                    </section>
                } }
        })}
            }
    }

    /// Return the Panel view with `ui` bound to this mount.
    pub(in super::super) fn panel(ui: &Ui) -> impl IntoView + use<> {
        view! { <Panel ui=*ui/> }
    }
}
pub(super) use self::panel_view::panel;
