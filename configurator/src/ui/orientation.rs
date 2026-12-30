//! Explicit orientation proposals share the reducer and its one-step history.
use core::iter::repeat_with;

use dashboard_configurator::orientation::repack_changed_views;

use super::{
    AriaAttributes as _,
    Category,
    ClassAttribute as _,
    CollectView as _,
    Edit,
    Editor,
    EditorError,
    Effect,
    ElementChild as _,
    FieldKey,
    FieldToken,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    IntoView,
    Notice,
    OnAttribute as _,
    Orientation,
    PropAttribute as _,
    Registry,
    RwSignal,
    Set as _,
    Show,
    StyleAttribute as _,
    TargetOwner,
    Ui,
    With as _,
    WithUntracked as _,
    component,
    error_text,
    event_target_value,
    on_cleanup,
    stage,
    view,
    widget_menu,
};

#[derive(Clone, Copy, PartialEq, Eq)]
/// Orientation setting targeted by a staged, revision-bound proposal.
pub(super) enum Scope {
    /// Mandatory device default inherited by Debug/Logs and unset overrides.
    Device,
    /// Optional orientation of the view with this stored ID.
    View(
        /// Stable view ID, not its candidate list position.
        u8,
    ),
    /// Optional Boot info orientation in the project startup profile.
    Status,
    /// Optional Splash orientation; artwork pixels remain until explicit reconversion.
    Splash,
}
/// Returns the stored orientation for `scope` in `editor`; `None` means inheritance or a missing view.
///
/// Device reads accepted configuration, view reads editing layout, and startup scopes read the project
/// startup profile.
fn stored(
    editor: &Editor,
    scope: Scope,
) -> Option<Orientation> {
    match scope {
        Scope::Device => Some(editor.preview().config().orientation),
        Scope::View(id) => {
            editor
                .editing_config()
                .views
                .iter()
                .find(|view| view.id == id)
                .and_then(|view| view.orientation)
        }
        Scope::Status => editor.startup_profile().status_orientation,
        Scope::Splash => editor.startup_profile().splash_orientation,
    }
}
/// Returns the visible registry-compatible label for orientation `scope`.
const fn label(scope: Scope) -> &'static str {
    match scope {
        Scope::Device => "Default screen orientation",
        Scope::View(_) => "View orientation",
        Scope::Status => "Boot info orientation",
        Scope::Splash => "Splash orientation",
    }
}
/// Returns pixel dimensions, cell-grid dimensions and mounting-flip text for `orientation`.
fn description(orientation: Orientation) -> String {
    let geometry = orientation.geometry();
    format!(
        "{} × {} · {} × {} grid{}",
        geometry.width(),
        geometry.height(),
        geometry.columns(),
        geometry.rows(),
        if orientation.inverted() {
            " \u{b7} mounting flipped 180\u{b0}"
        } else {
            ""
        }
    )
}

/// Private `Picker` builder and its mount call.
// CLIPPY-LOCAL V273 — Picker has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Picker has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V274 — TypedBuilder emits an uninhabited missing-prop marker for Picker.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Picker"
)]
// CLIPPY-LOCAL V275 — Leptos rebinds the Picker props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Picker props while unpacking the generated builder"
)]
mod picker_view {
    use super::*;
    /// Returns a staged orientation picker for `scope` in `ui`. Proposals capture field
    /// authority and are cleared on external edits; layout previews use shared repacking.
    /// Apply cancels pointer/menu state, rechecks the token and dispatches one project edit.
    /// Failed repacking blocks Apply; artwork bytes remain retained across shape mismatch.
    #[component]
    fn Picker(
        /// Shared editor and layout interaction state.
        ui: Ui,
        /// Device, view or startup override to propose.
        scope: Scope,
    ) -> impl IntoView {
        let proposed = RwSignal::new(None::<(FieldToken, Option<Orientation>)>);
        let current = move || ui.editor.with(|editor| stored(editor, scope));
        let effective =
            move || current().unwrap_or_else(|| ui.editor.with(|editor| editor.preview().config().orientation));
        let id = move || {
            match scope {
                Scope::Device => Registry::dom_id(FieldKey::Orientation, TargetOwner::Root),
                Scope::View(id) => {
                    ui.editor.with(|editor| {
                        Registry::dom_id(
                            FieldKey::ViewOrientation,
                            TargetOwner::View(
                                editor
                                    .editing_config()
                                    .views
                                    .iter()
                                    .position(|view| view.id == id)
                                    .unwrap_or(0),
                            ),
                        )
                    })
                }
                Scope::Status => Registry::dom_id(FieldKey::StatusOrientation, TargetOwner::Root),
                Scope::Splash => Registry::dom_id(FieldKey::SplashOrientation, TargetOwner::Root),
            }
        };
        let effect = Effect::new(move |_| {
            let token = ui.editor.with(Editor::field_token);
            if proposed.get_untracked().is_some_and(|proposal| proposal.0 != token) {
                proposed.set(None);
            }
        });
        on_cleanup(move || effect.stop());
        // CLIPPY-LOCAL V093 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for Picker (8 tags)"
        )]
        {
            view! { <section class="orientation-card" aria-label=label(scope)>
                    <div class="orientation-heading"><strong>{label(scope)}</strong><span class="orientation-effective">{move ||format!("{}{}",if current().is_none(){"Inherited \u{b7} "}else{""}, description(effective()))}</span></div>
                    <select id=id aria-label=label(scope) disabled=move ||ui.inspection_active()
                        prop:value=move ||format!("{:?}",proposed.get().map_or_else(current, |proposal|proposal.1))
                        on:change=move |event| { let value=event_target_value(&event); let orientation=Orientation::ALL.into_iter().find(|current_orientation|format!("{:?}",Some(*current_orientation))==value); proposed.set(Some((ui.editor.with_untracked(Editor::field_token),orientation))); }>
                        <Show when=move ||scope!=Scope::Device><option value="None">"Use device default"</option></Show>
                        {Orientation::ALL.into_iter().map(|orientation|{
            // CLIPPY-LOCAL V094 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Picker (1 tag)")]
            { view!{<option value=format!("{:?}",Some(orientation))>{match orientation {Orientation::Landscape=>"Landscape \u{b7} 320 \u{d7} 240",Orientation::Portrait=>"Portrait \u{b7} 240 \u{d7} 320",Orientation::LandscapeInverted=>"Landscape \u{b7} flipped 180\u{b0}",Orientation::PortraitInverted=>"Portrait \u{b7} flipped 180\u{b0}"}}</option>} }
            }).collect_view()}
                    </select>
                    <div class="mini-grid" style=move ||format!("grid-template-columns:repeat({},1fr)",effective().geometry().columns()) aria-hidden="true">{repeat_with(||{
            // CLIPPY-LOCAL V095 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Picker (1 tag)")]
            { view!{<i></i>} }
            }).take(8).collect_view()}</div>
                    <Show when=move ||scope==Scope::Device><p class="hint">"Debug and Logs inherit this default. Views, Boot info and Splash can override it. A/B/X/Y and encoder actions keep their physical identities."</p></Show>
                    <Show when=move ||proposed.get().is_some()>{move ||proposed.get().map(|(token,orientation)|{
                        let result=ui.editor.with(|editor| {
                            let before=editor.preview().config(); let mut next=before.clone();
                            match scope {Scope::Device=>next.orientation=orientation.unwrap_or_default(),Scope::View(view_id)=>{if let Some(view)=next.views.iter_mut().find(|display_view|display_view.id==view_id){view.orientation=orientation;}},Scope::Status | Scope::Splash=>{}}
                            let affected=next.views.iter().filter(|view|before.view_orientation(view.id).map(Orientation::geometry)!=next.view_orientation(view.id).map(Orientation::geometry)).count();
                            repack_changed_views(before,&mut next).map(|moved|(affected,moved))
                        });
                        let summary=match result {Ok((views,moved))=>format!("Proposed: {}. {} inherited/selected views repacked; {} widgets moved. Settings, spans and order are preserved. One Undo restores the complete project.",description(orientation.unwrap_or_else(||ui.editor.with(|editor| editor.preview().config().orientation))),views,moved),Err(error)=>error_text(error)};
                        let layouts=ui.editor.with(|editor| {
                            let before=editor.preview().config();let mut next=before.clone();
                            match scope {Scope::Device=>next.orientation=orientation.unwrap_or_default(),Scope::View(view_id)=>{if let Some(target_view)=next.views.iter_mut().find(|candidate|candidate.id==view_id){target_view.orientation=orientation;}},Scope::Status | Scope::Splash=>{}}
                            if repack_changed_views(before,&mut next).is_err(){return Vec::new();}
                            next.views.iter().filter(|view|before.view_orientation(view.id)!=next.view_orientation(view.id)).map(|view|{
                                let geometry=view.orientation.unwrap_or(next.orientation).geometry();
                                let tiles=next.widgets.iter().filter(|widget|widget.view==view.id).filter_map(|widget|widget.placement.rect_in(geometry).map(|rect|(format!("#{} {}",widget.id,widget.label),format!("left:{}%;top:{}%;width:{}%;height:{}%",f64::from(rect.x)*100.0_f64/f64::from(geometry.width()),(f64::from(rect.y)-26.0_f64)*100.0_f64/(f64::from(geometry.height())-26.0_f64),f64::from(rect.width)*100.0_f64/f64::from(geometry.width()),f64::from(rect.height)*100.0_f64/(f64::from(geometry.height())-26.0_f64))))).collect::<Vec<_>>();
                                (view.name.to_string(),geometry,tiles)
                            }).collect::<Vec<_>>()
                        });
                        // CLIPPY-LOCAL V096 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Picker (5 tags)")]
            { view!{<div class="orientation-proposal"><p role="status">{summary}</p>
                            <div class="orientation-layouts">{layouts.into_iter().map(|(name,geometry,tiles)|{
            // CLIPPY-LOCAL V097 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Picker (3 tags)")]
            { view!{<figure><figcaption>{name}</figcaption><div class="orientation-layout" style=format!("aspect-ratio:{}/{}",geometry.width(),geometry.height().saturating_sub(26))>{tiles.into_iter().map(|(label,style)|{
            // CLIPPY-LOCAL V098 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Picker (1 tag)")]
            { view!{<span style=style>{label}</span>} }
            }).collect_view()}</div></figure>} }
            }).collect_view()}</div><p class="hint">"2 × 1 stays horizontal in both shapes. Custom Splash artwork keeps its current pixels until reconverted to the effective shape."</p>
                            <button class="primary" disabled=result.is_err() on:click=move |_| {
                                stage::cancel(&ui);widget_menu::close(&ui,false);
                                let success=ui.run(|editor| {
                                    if editor.field_token()!=token{return Err(EditorError::StaleToken);}
                                    match scope {
                                        Scope::Device=>editor.apply(Edit::SetOrientation(orientation.unwrap_or_default())),
                                        Scope::View(view_id)=>editor.apply(Edit::SetViewOrientation{id: view_id,orientation}),
                                        Scope::Status|Scope::Splash=>{let mut profile=editor.startup_profile();if scope==Scope::Status{profile.status_orientation=orientation;}else{profile.splash_orientation=orientation;}editor.set_startup_profile(profile)}
                                    }
                                });
                                if success {ui.event(&Notice::info(Category::Editor,"orientation.changed",Some(label(scope)),"Orientation accepted as one project transaction"));proposed.set(None);}
                            }>"Apply orientation"</button><button on:click=move |_|proposed.set(None)>"Cancel"</button>
                        </div>} }
                    })}</Show>
                </section> }
        }
    }

    /// Return the Picker view with `ui`, `scope` bound to this mount.
    pub(in super::super) fn picker(
        ui: &Ui,
        scope: Scope,
    ) -> impl IntoView + use<> {
        view! { <Picker ui=*ui scope/> }
    }
}
pub(super) use self::picker_view::picker;
