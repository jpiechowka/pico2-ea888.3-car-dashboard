//! Separate best-effort relay lease. No polling, job slots, raw text or recursive notices.
use core::time::Duration;

use dashboard_configurator::diagnostic_relay::Queue;
use dashboard_configurator::events::Event as StudioEvent;
use dashboard_helper_protocol::decode;
use dashboard_helper_protocol::diagnostics::Response;
use num_traits::ToPrimitive as _;
use wasm_bindgen_futures::spawn_local;

use super::{
    ClassAttribute as _,
    Effect,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    IntoView,
    IsDisposed as _,
    LocalStorage,
    OnAttribute as _,
    PropAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    StoredValue,
    TimeoutHandle,
    Track as _,
    Ui,
    Update as _,
    UpdateValue as _,
    WithUntracked as _,
    WithValue as _,
    WorkspaceState,
    component,
    event_target_checked,
    helper,
    now,
    on_cleanup,
    set_timeout_with_handle,
    view,
};
#[derive(Clone, Copy)]
/// Mount-owned optional helper relay resources; one abortable request and deadline at a time.
pub(super) struct State {
    /// Session-only explicit relay opt-in.
    enabled: RwSignal<bool>,
    /// Pure bounded queue and dispatched-lease accounting.
    queue: StoredValue<Queue>,
    /// Saturating reactive invalidation tick for nonreactive queue mutations.
    changed: RwSignal<u64>,
    /// Abort controller for the current network request, retained until settlement.
    abort: StoredValue<Option<web_sys::AbortController>, LocalStorage>,
    /// Two-second deadline for the current request.
    timer: StoredValue<Option<TimeoutHandle>>,
    /// Bounded static relay status text, never recursively added to the event store.
    message: RwSignal<&'static str>,
}
impl State {
    /// Returns disabled relay state in the current Leptos owner; installation attaches lifecycle cleanup separately.
    pub(super) fn new() -> Self {
        Self {
            enabled: RwSignal::new(false),
            queue: StoredValue::new(Queue::default()),
            changed: RwSignal::new(0),
            abort: StoredValue::new_local(None),
            timer: StoredValue::new(None),
            message: RwSignal::new("Off; browser diagnostics stay local."),
        }
    }

    /// Notifies reactive displays of queue changes, ignoring disposed owners and saturating the tick.
    fn changed(self) { self.changed.update(|epoch| *epoch = epoch.saturating_add(1)); }

    /// Applies helper `epoch` and requested `enabled` state, aborting an in-flight network request on change.
    /// Queue ownership remains until settlement; changed state updates bounded status text.
    fn synchronize(
        self,
        epoch: Option<u64>,
        enabled: bool,
    ) {
        let mut changed = false;
        self.queue
            .update_value(|queue| changed = queue.synchronize(epoch, enabled));
        if changed {
            if let Some(abort) = self.abort.get_value() {
                abort.abort();
            }
            self.message.set(if !enabled {
                "Off; browser diagnostics stay local."
            } else if epoch.is_none() {
                "Unavailable: connect the local helper to forward context."
            } else {
                "Ready; only newly admitted Warn/Error context is forwarded."
            });
            self.changed();
        }
    }

    /// Attaches `handles` helper/opt-in effects and mount cleanup; changes flush admitted queued work.
    /// Cleanup aborts fetch, clears deadline and disables/discards queued events without claiming delivery.
    pub(super) fn install(
        self,
        handles: &Ui,
    ) {
        let ui = *handles;
        let effect = Effect::new(move |_| {
            let epoch = helper::relay_epoch(&ui);
            let enabled = self.enabled.get();
            self.synchronize(epoch, enabled);
            flush(&ui);
        });
        on_cleanup(move || effect.stop());
        on_cleanup(move || {
            if let Some(Some(abort)) = self.abort.try_get_value() {
                abort.abort();
            }
            if let Some(Some(timer)) = self.timer.try_get_value() {
                timer.clear();
            }
            self.queue.update_value(|queue| {
                if queue.synchronize(None, false) {
                    self.changed();
                }
            });
        });
    }
}
/// Offers local `event` using `ui`'s accepted revision/workspace and current helper epoch, then attempts one
/// flush.
///
/// Queue policy admits only bounded allowlisted Warn/Error context; local message/subject text is not sent.
pub(super) fn offer(
    ui: &Ui,
    event: &StudioEvent,
) {
    let state = ui.relay;
    let epoch = helper::relay_epoch(ui);
    let enabled = state.enabled.get_untracked();
    let revision = ui.editor.with_untracked(|editor| editor.accepted_revision().get());
    let workspace = ui.workspace.with_untracked(WorkspaceState::active);
    let tick = now().max(0.0).to_u64().unwrap_or(u64::MAX);
    state.synchronize(epoch, enabled);
    state
        .queue
        .update_value(|queue| queue.offer(event, revision, workspace, tick));
    state.changed();
    flush(ui);
}
/// Starts at most one queued batch for `handles` with a two-second abort deadline.
///
/// Setup/network/decode/timeout failures settle as dropped without retry. Completion updates
/// current-generation status only, releases request resources, and starts the next batch; disposed owners
/// stop publication.
fn flush(handles: &Ui) {
    let ui = *handles;
    let state = ui.relay;
    let mut prepared = None;
    state.queue.update_value(|queue| prepared = queue.begin());
    let Some((lease, body)) = prepared else {
        return;
    };
    let Ok(abort) = web_sys::AbortController::new() else {
        state.queue.update_value(|queue| {
            let current = queue.settle(lease, None);
            debug_assert!(current, "fresh relay lease lost before dispatch");
        });
        state
            .message
            .set("Relay unavailable; context dropped, browser history retained.");
        state.changed();
        return;
    };
    let cancel = abort.clone();
    let Ok(timer) = set_timeout_with_handle(move || cancel.abort(), Duration::from_secs(2)) else {
        state.queue.update_value(|queue| {
            let current = queue.settle(lease, None);
            debug_assert!(current, "fresh relay lease lost before dispatch");
        });
        state
            .message
            .set("Relay timeout could not be scheduled; context dropped.");
        state.changed();
        return;
    };
    state.abort.set_value(Some(abort.clone()));
    state.timer.set_value(Some(timer));
    state.message.set("Sending bounded diagnostic context\u{2026}");
    state.changed();
    spawn_local(async move {
        let result = helper::relay_post(&ui, lease.epoch(), &body, &abort)
            .await
            .ok()
            .and_then(|bytes| decode::<Response>(&bytes).ok())
            .filter(|reply| reply.admitted.checked_add(reply.dropped) == Some(lease.count()));
        timer.clear();
        let mut current = false;
        if state
            .queue
            .try_update_value(|queue| current = queue.settle(lease, result))
            .is_none()
        {
            return;
        }
        if !state.abort.is_disposed() {
            state.abort.set_value(None);
        }
        state.timer.set_value(None);
        if current {
            state.message.set(if result.is_some() {
                "Helper acknowledged context admission; terminal display is best effort."
            } else {
                "Relay request failed or timed out; batch dropped without replay. Browser history retained."
            });
        }
        state.changed();
        flush(&ui);
    });
}

/// Return the Controls view with `ui` bound to this mount.
pub(super) fn controls(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V276 — Controls has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Controls has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V277 — TypedBuilder emits an uninhabited missing-prop marker for Controls.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Controls"
    )]
    // CLIPPY-LOCAL V278 — Leptos rebinds the Controls props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Controls props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns relay opt-in, disclosure and queue/admission/drop status controls for `ui`.
        fn Controls(
            /// Persistent Studio owner containing relay state and helper connection.
            ui: Ui
        ) -> impl IntoView {
            let state = ui.relay;
            // CLIPPY-LOCAL V099 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Controls (4 tags)"
            )]
            {
                view! {<div class="event-console">
                    <label><input type="checkbox" prop:checked=move||state.enabled.get() on:change=move|event|state.enabled.set(event_target_checked(&event))/><span>"Forward Warn/Error context to local helper terminal (this session)"</span></label>
                    <p class="hint">"Sends only severity, category, approved code, workspace, event sequence, client time and accepted revision. Messages, subjects, configuration and artwork stay in the browser. Use Studio.ps1 -Serve -IncludeHelper to see this relay beside the web server logs."</p>
                    <p class="hint" role="status">{move||{state.changed.track();state.queue.with_value(|queue|format!("{} · {} queued · {} admitted · {} dropped{}",state.message.get(),queue.queued(),queue.admitted(),queue.dropped(),if queue.busy(){" \u{b7} one request pending"}else{""}))}}</p>
                </div>}
            }
        }

        view! { <Controls ui=*ui/> }
    }
}
