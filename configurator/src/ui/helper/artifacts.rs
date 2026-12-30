//! Downloads preserve the identity of a completed native build across later edits.
use dashboard_configurator::helper_client::ArtifactDisplayCache;

use super::{
    Action,
    ClassAttribute as _,
    CollectView as _,
    ElementChild as _,
    GlobalAttributes as _,
    IntoView,
    Memo,
    OnAttribute as _,
    SetValue as _,
    StoredValue,
    Ui,
    UpdateValue as _,
    With as _,
    component,
    io,
    operation_unavailable,
    send,
    view,
};

/// Return the Panel view with `ui` bound to this mount.
pub(super) fn panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V216 — Panel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Panel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V217 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
    )]
    // CLIPPY-LOCAL V218 — Leptos rebinds the Panel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Panel props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns retained-artifact download/flash controls for `ui`, using a memoized
        /// accepted-content identity only for display/eligibility. Explicit actions pass
        /// the selected artifact to the helper, which independently rechecks authority.
        fn Panel(
            /// Studio owner of accepted project/options, session artifacts and device confirmation.
            ui: Ui
        ) -> impl IntoView {
            let state = ui.helper;
            let cache = StoredValue::new(ArtifactDisplayCache::default());
            let current = Memo::new(move |_| {
                if ui.project_store.restoring() {
                    return None;
                }
                ui.editor.with(|editor| {
                    ui.build.with(|selection| {
                        let mut identity = None;
                        cache.update_value(|display_cache| identity = display_cache.inspect(editor, selection).ok());
                        identity
                    })
                })
            });
            // CLIPPY-LOCAL V044 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Panel (2 tags)"
            )]
            {
                view! {
                        <details class="build-disclosure" open><summary>"Admitted firmware files"</summary>
                            <p>"A successful build appears here only after its image and UF2 checks pass. The helper retains the latest two files for this session. Editing your project leaves older files available and marks them as different."</p>
                            <p hidden=move ||state.view.with(|panel|!panel.artifacts.is_empty())>"No admitted firmware file in this helper session."</p>
                            {move ||state.view.with(|panel|panel.artifacts.clone()).into_iter().map(|artifact| {
                                let status=artifact.clone(); let selected=artifact.clone(); let flash=artifact.clone(); let eligible=artifact.clone();
                                // CLIPPY-LOCAL V045 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (10 tags)")]
                { view! {<div class="helper-artifact"><strong>{format!("{:?} · {} bytes",artifact.options.requested.mode,artifact.uf2_bytes)}</strong>
                                    <span class="chip">{move ||if current.with(|current_build|current_build.as_ref().is_some_and(|prepared_build|prepared_build.matches_artifact(&status))){"MATCHES ACCEPTED PROJECT"}else{"DIFFERENT PROJECT / OPTIONS"}}</span>
                                    <small>"Image checks passed · physical hardware remains unverified"</small>
                                    <dl><dt>"Project SHA256"</dt><dd><code>{artifact.project_sha256.as_str().to_owned()}</code></dd><dt>"UF2 SHA256"</dt><dd><code>{artifact.uf2_sha256.as_str().to_owned()}</code></dd></dl>
                                    <button disabled=move ||operation_unavailable(&ui)||io::Download::Firmware.recent(&ui) on:click=move |_|{if operation_unavailable(&ui)||io::Download::Firmware.recent(&ui){return;}state.download.set_value(Some(selected.clone()));send(&ui,Action::Download);}>"Download verified UF2"</button>
                                    <button class="primary" disabled=move ||operation_unavailable(&ui)||!current.with(|current_build|current_build.as_ref().is_some_and(|prepared_build|prepared_build.matches_artifact(&eligible)))||state.device.with(|device|device.acknowledgement().is_none())
                                        on:click=move |_|{if operation_unavailable(&ui)||ui.snapshot_blocked(){return;}state.flashing.set_value(Some(flash.clone()));send(&ui,Action::Flash);}>"Flash selected Pico 2 W"</button>
                                    <small>"Flashing requires a matching accepted project and build options, a fresh device inspection, and your board confirmation. It writes, verifies, then requests reboot. Cancellation after writing starts can leave an unknown result."</small>
                                </div>} }
                            }).collect_view()}
                        </details>
                    }
            }
        }

        view! { <Panel ui=*ui/> }
    }
}
