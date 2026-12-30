//! Explicit, selected cleanup; protected and incomplete attempts stay read-only.
use dashboard_helper_protocol::BuildAttemptState;
use num_traits::ToPrimitive as _;

use super::{
    Action,
    ClassAttribute as _,
    CollectView as _,
    ElementChild as _,
    Get as _,
    GlobalAttributes as _,
    IntoView,
    OnAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    Ui,
    With as _,
    WithUntracked as _,
    component,
    operation_unavailable,
    send,
    view,
};

/// Requests cleanup of attempt `id` in `ui` only when operations are available and the latest admitted
/// storage view still grants a cleanup ID.
///
/// Otherwise does nothing; the helper rechecks ownership/protection before any filesystem removal.
fn remove(
    ui: &Ui,
    id: &str,
) {
    if operation_unavailable(ui) {
        return;
    }
    let Some(attempt_id) = ui
        .helper
        .view
        .with_untracked(|panel| panel.storage.as_ref()?.cleanup_id(id))
    else {
        return;
    };
    ui.helper.removing_build.set_value(Some(attempt_id));
    send(ui, Action::CleanupBuild);
}

/// Return `bytes` in MiB to one decimal place. The admitted report contains at
/// most 21 attempts of 16 GiB each, so even the sum fits exactly in a double.
fn mebibytes(bytes: u64) -> String {
    bytes.to_f64().map_or_else(
        || "Unavailable".into(),
        |size| format!("{:.1} MiB", size / 1_048_576.0_f64),
    )
}

/// Return the Panel view with `ui` bound to this mount.
pub(super) fn panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V228 — Panel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Panel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V229 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
    )]
    // CLIPPY-LOCAL V230 — Leptos rebinds the Panel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Panel props while unpacking the generated builder"
    )]
    {
        /// Returns `ui`'s retained-build inventory and per-attempt confirmation controls.
        /// Protected/incomplete attempts stay read-only; deletion requires explicit confirmation
        /// and a fresh cleanup check. Rendering the panel does not fetch inventory or remove files.
        #[component]
        fn Panel(
            /// Shared helper storage inspection, cleanup selection and confirmation state.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V058 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Panel (3 tags)"
            )]
            {
                view! {<details class="build-disclosure"><summary>"Build storage"</summary>
                        <p>"Review the files retained by local builds. Removing an attempt frees its compiler output and saved inputs; your open Studio project and the Pico are unchanged."</p>
                        <div class="helper-actions"><button disabled=move ||operation_unavailable(&ui) on:click=move |_|send(&ui,Action::Storage)>"Refresh build storage"</button></div>
                        {move ||ui.helper.view.with(|panel|panel.storage.clone()).map(|storage| {
                            let message=storage.explanation().to_owned();
                            // CLIPPY-LOCAL V059 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (1 tag)")]
                { view! {<p class="build-note" role="status">{message}</p>{storage.report().map_or_else(|_| None, |report| {
                                let bytes=report.attempts.iter().map(|attempt|attempt.bytes).sum::<u64>();
                                Some({
                // CLIPPY-LOCAL V060 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (1 tag)")]
                { view! {<p>{format!("{} attempts · {} retained",report.attempts.len(),mebibytes(bytes))}</p>
                                    {report.attempts.iter().map(|attempt| {
                                        let confirming=RwSignal::new(false);
                                        let id=attempt.attempt_id.as_str().to_owned();
                                        let closed=attempt.state!=BuildAttemptState::Incomplete;
                                        let eligible=!attempt.protected&&closed;
                                        let label=match attempt.state {BuildAttemptState::Artifact=>"Successful build",BuildAttemptState::Failed=>"Failed build",BuildAttemptState::Incomplete=>"Interrupted \u{b7} review required"};
                                        // CLIPPY-LOCAL V061 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (10 tags)")]
                { view! {<div class="helper-artifact"><strong>{label}</strong><span class="chip">{mebibytes(attempt.bytes)}</span>
                                            <code>{attempt.attempt_id.as_str().to_owned()}</code>
                                            {(attempt.protected&&attempt.state==BuildAttemptState::Artifact).then(||{
                // CLIPPY-LOCAL V062 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (1 tag)")]
                { view!{<small>"In use by a retained firmware file. Download what you need, then restart the helper to release its session. Rebuild before flashing afterward."</small>} }
                })}
                                            {(!closed).then(||{
                // CLIPPY-LOCAL V063 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (1 tag)")]
                { view!{<small>"Process closure was not confirmed. Studio will not delete this attempt automatically."</small>} }
                })}
                                            <div class="helper-actions" hidden=move ||confirming.get()><button disabled=move ||!eligible||operation_unavailable(&ui) on:click=move |_|confirming.set(true)>"Remove build files"</button></div>
                                            <div class="build-caution" hidden=move ||!confirming.get()><p>"Permanently remove this attempt's local build files and diagnostic evidence? Download any logs or firmware you want to keep first."</p>
                                                <div class="helper-actions"><button disabled=move ||!eligible||operation_unavailable(&ui) on:click=move |_|{confirming.set(false);remove(&ui,&id);}>"Confirm removal"</button><button on:click=move |_|confirming.set(false)>"Keep files"</button></div>
                                            </div>
                                        </div>} }
                                    }).collect_view()}
                                } }
                })
                            })}
                            } }
                        })}
                        <small class="build-note">"Limits: 16 successful attempts / 8 GiB and four failed records. A new build reserves up to 4 GiB of scratch space plus free-space headroom, so admission can stop before the retained limit is full. Unknown files are kept for manual review."</small>
                    </details>}
            }
        }

        view! { <Panel ui=*ui/> }
    }
}
