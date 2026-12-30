//! Recovery records are observations, never permission to resume programming.
use dashboard_helper_protocol::{FlashPhase, WriteOutcome};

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

/// Queue explicit local cleanup of history `id` through `ui` only while operations are available and the
/// current history contains that valid attempt ID.
///
/// Invalid or stale selection is ignored; no device programming/resume action is issued.
fn remove(
    ui: &Ui,
    id: &str,
) {
    if operation_unavailable(ui)
        || !ui.helper.view.with_untracked(|panel| {
            panel
                .history
                .as_ref()
                .is_some_and(|history| history.attempts.iter().any(|attempt| attempt.job_id.as_str() == id))
        })
    {
        return;
    }
    let Ok(attempt_id) = dashboard_helper_protocol::AttemptId::new(id) else {
        return;
    };
    ui.helper.removing.set_value(Some(attempt_id));
    send(ui, Action::Cleanup);
}

/// Return the Panel view with `ui` bound to this mount.
pub(super) fn panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V222 — Panel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Panel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V223 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
    )]
    // CLIPPY-LOCAL V224 — Leptos rebinds the Panel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Panel props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns persisted flash-attempt observations and per-record confirmation controls
        /// for `ui`. Historical verification is labelled as past evidence, never current
        /// device state; removal requires the separate confirmation click.
        fn Panel(
            /// Connected Studio helper state containing validated recovery-history observations.
            ui: Ui
        ) -> impl IntoView {
            view! { {move ||ui.helper.view.with(|panel|panel.history.clone()).map(|history|{
            // CLIPPY-LOCAL V050 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (2 tags)")]
            { view! {
                    <details class="build-disclosure"><summary>{format!("Flash history · {} recorded attempts",history.attempts.len())}</summary>
                        <p>"These records survive a helper restart. They never resume a write or reboot automatically. A past verification describes that attempt; it does not prove what is connected or running now."</p>
                        <p>"Up to 16 attempts are retained. Remove a reviewed record to make room; download its job logs first if you need them."</p>
                        {history.attempts.iter().map(|attempt| {
                            let confirming = RwSignal::new(false);
                            let id = attempt.job_id.as_str().to_owned();
                            let phase=match attempt.phase {FlashPhase::Unpublished=>"Preparation incomplete",FlashPhase::IntentArmed=>"Write intent recorded",FlashPhase::LoadCompleted=>"Transfer finished",FlashPhase::VerificationConfirmed=>"Payload verification recorded",FlashPhase::RebootArmed=>"Reboot intent recorded",FlashPhase::RebootCompleted=>"Reboot request completed",FlashPhase::Interrupted=>"Attempt interrupted"};
                            let outcome=match attempt.recovery_write_outcome {WriteOutcome::NotStarted=>"No write intent published",WriteOutcome::Verified=>"Previously verified payload",WriteOutcome::InProgress | WriteOutcome::TransferredUnverified | WriteOutcome::Unknown=>"Write result unknown"};
                            // CLIPPY-LOCAL V051 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (12 tags)")]
            { view! {<div class="helper-artifact"><strong>{phase}</strong><span class="chip">{outcome}</span>
                                <dl><dt>"Attempt"</dt><dd><code>{attempt.job_id.as_str().to_owned()}</code></dd>
                                    {attempt.device_id.as_ref().map(|device_id|{
            // CLIPPY-LOCAL V052 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (3 tags)")]
            { view!{<dt>"Device selection"</dt><dd><code>{device_id.as_str().to_owned()}</code></dd>} }
            })}
                                    {attempt.exit.map(|exit|{
            // CLIPPY-LOCAL V053 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (2 tags)")]
            { view!{<dt>"Process exit"</dt><dd>{format!("{} (0x{:08X})",exit.interpreted_i32,exit.windows_u32)}</dd>} }
            })}
                                </dl>
                                <small>"To try again: reconnect in BOOTSEL, scan and inspect the device, confirm its board type, and explicitly choose a matching firmware file."</small>
                                <div class="helper-actions" hidden=move ||confirming.get()><button disabled=move ||operation_unavailable(&ui) on:click=move |_|confirming.set(true)>"Remove local record"</button></div>
                                <div class="build-caution" hidden=move ||!confirming.get()>
                                    <p>"Permanently remove this attempt's local recovery record? This does not change the Pico or its firmware. The record cannot be restored from Studio."</p>
                                    <div class="helper-actions"><button disabled=move ||operation_unavailable(&ui) on:click=move |_|{confirming.set(false);remove(&ui,&id);}>"Confirm removal"</button><button on:click=move |_|confirming.set(false)>"Keep record"</button></div>
                                </div>
                            </div>} }
                        }).collect_view()}
                    </details>
                } }
            })} }
        }

        view! { <Panel ui=*ui/> }
    }
}
