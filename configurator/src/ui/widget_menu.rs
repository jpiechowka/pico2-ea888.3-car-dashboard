//! Canvas-current context-menu adapter with snapshot authority and deferred focus restoration.
use dashboard_configurator::geometry::{ContentRect, panel_point_in};
use dashboard_configurator::widget_actions::{Direction, WidgetMenu, menu_position};
use leptos::{ev, html};

use super::{
    AriaAttributes as _,
    ClassAttribute as _,
    CollectView as _,
    Editor,
    Effect,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    IntoView,
    JsCast as _,
    NodeRef,
    NodeRefAttribute as _,
    OnAttribute as _,
    RwSignal,
    Set as _,
    StoredValue,
    StyleAttribute as _,
    Ui,
    With as _,
    WithUntracked as _,
    WithValue as _,
    browser_warning,
    component,
    on_cleanup,
    request_animation_frame,
    stage,
    view,
    window_event_listener,
};

#[derive(Clone)]
/// Open browser popup with reducer-owned actions and viewport-relative anchor.
pub(super) struct Menu {
    /// Revision/selection-bound move/delete/overlap-selection authority.
    actions: WidgetMenu,
    /// Client CSS-pixel origin, measured from pointer or widget centre.
    anchor: (f64, f64),
}

impl Menu {
    /// Return the captured widget ID for accessibility and active-menu checks.
    pub(super) const fn target(&self) -> u16 { self.actions.target() }
}

/// Returns the mounted HTML widget node for `id`, or None without window/document/matching HTML element.
fn widget_element(id: u16) -> Option<web_sys::HtmlElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id(&format!("widget-{id}"))?
        .dyn_into()
        .ok()
}

/// Clears `ui`'s menu; when `restore_focus` is true, best-effort focuses its former target if still mounted.
/// Missing nodes/focus failures are ignored; does nothing when no menu is open.
pub(super) fn close(
    ui: &Ui,
    restore_focus: bool,
) {
    let menu = ui.menu.get_untracked();
    if let Some(active_menu) = menu {
        ui.menu.set(None);
        if restore_focus
            && let Some(element) = widget_element(active_menu.actions.target())
            && element.focus().is_err()
        {
            browser_warning("Browser focus unavailable");
        }
    }
}

/// Opens `ui`'s menu for widget `id` at client CSS-pixel `anchor` only while canvas identity is current.
///
/// Cancels pointer state/old menu, maps overlap point through displayed geometry, then selects through the
/// reducer. Selection errors use normal UI reporting and leave the menu closed; coordinate failure retains
/// target-only actions.
fn open(
    ui: &Ui,
    id: u16,
    anchor: (f64, f64),
) {
    if !ui.canvas_current() {
        return;
    }
    let pixels_before = ui.canvas_identity();
    stage::cancel(ui);
    close(ui, false);
    let point = ui.canvas.get_untracked().and_then(|canvas| {
        let bounds = canvas.get_bounding_client_rect();
        panel_point_in(
            ui.pixel_geometry.get_untracked(),
            ContentRect {
                left: bounds.left(),
                top: bounds.top(),
                width: bounds.width(),
                height: bounds.height(),
            },
            anchor.0,
            anchor.1,
        )
        .ok()
    });
    let mut actions = None;
    if !ui.run(|editor| {
        actions = Some(WidgetMenu::open(editor, id, point)?);
        Ok(editor.revision())
    }) {
        return;
    }
    if let Some(current_actions) = actions {
        ui.canvas_selection(pixels_before);
        ui.menu.set(Some(Menu {
            actions: current_actions,
            anchor,
        }));
    }
}

/// Consumes context-menu `event` defaults/propagation and opens `ui` widget `id` at its client coordinates if
/// canvas-current.
pub(super) fn open_pointer(
    ui: &Ui,
    id: u16,
    event: &web_sys::MouseEvent,
) {
    event.prevent_default();
    event.stop_propagation();
    open(ui, id, (f64::from(event.client_x()), f64::from(event.client_y())));
}

/// Opens `ui` widget `id`'s menu at its mounted element centre; missing elements or stale canvas leave it closed.
pub(super) fn open_keyboard(
    ui: &Ui,
    id: u16,
) {
    if let Some(element) = widget_element(id) {
        let bounds = element.get_bounding_client_rect();
        open(
            ui,
            id,
            (
                bounds.left() + bounds.width() / 2.0_f64,
                bounds.top() + bounds.height() / 2.0_f64,
            ),
        );
    }
}

/// Installs `handles` menu invalidation on stale editor/canvas, resize, scroll and blur, with owner-cleanup listener
/// removal. Requires an active reactive owner; invalidation closes without stealing focus.
pub(super) fn install(handles: &Ui) {
    let ui = *handles;
    // A menu is a snapshot of one editor revision. File import, undo, a field
    // edit or another selection must never redirect an old menu action.
    let effect = Effect::new(move |_| {
        let current = ui.editor.with(|editor| {
            ui.menu.with(|menu| {
                menu.as_ref()
                    .is_none_or(|current_menu| current_menu.actions.is_current(editor))
            })
        });
        if !current || !ui.canvas_current() {
            close(&ui, false);
        }
    });
    on_cleanup(move || effect.stop());
    let resize = window_event_listener(ev::resize, move |_| close(&ui, false));
    let scroll = window_event_listener(ev::scroll, move |_| close(&ui, false));
    let blur = window_event_listener(ev::blur, move |_| close(&ui, false));
    on_cleanup(move || {
        resize.remove();
        scroll.remove();
        blur.remove();
    });
}

/// Schedules best-effort focus in `handles` for optional widget `id`, falling back to the grid after
/// reactive DOM updates.
///
/// Callback checks original field token, closed-menu state and signal lifetime; stale/disposed requests do
/// nothing.
fn focus_target(
    handles: &Ui,
    id: Option<u16>,
) {
    let ui = *handles;
    // Deletion and selection update the DOM at the next reactive boundary.
    let token = ui.editor.with_untracked(Editor::field_token);
    request_animation_frame(move || {
        if ui.editor.try_with_untracked(|editor| editor.field_token() == token) != Some(true)
            || ui.menu.try_with_untracked(Option::is_none) != Some(true)
        {
            return;
        }
        let element = id.and_then(widget_element).or_else(|| {
            web_sys::window()?
                .document()?
                .get_element_by_id("widget-grid")?
                .dyn_into::<web_sys::HtmlElement>()
                .ok()
        });
        if let Some(target_element) = element
            && target_element.focus().is_err()
        {
            browser_warning("Browser focus unavailable");
        }
    });
}

/// Executes `menu`'s `direction` move through `ui` only if canvas-current and reducer movement remains
/// admissible.
///
/// Closes the menu, reports reducer results and schedules guarded target focus, including retained invalid
/// repair outcomes.
fn move_widget(
    ui: &Ui,
    menu: &WidgetMenu,
    direction: Direction,
) {
    if !ui.canvas_current() || !ui.editor.with_untracked(|editor| menu.can_move(editor, direction)) {
        return;
    }
    close(ui, false);
    ui.confirm_feedback(ui.run(|editor| menu.move_widget(editor, direction)));
    focus_target(ui, Some(menu.target()));
}

/// Handles menu `event` for `ui` and mounted root `element`: Escape/Tab close, arrows/Home/End move
/// menu-item focus.
///
/// Arrow navigation wraps and includes aria-disabled items; query/focus failures are ignored. Tab's native
/// default remains enabled.
fn keyboard(
    ui: &Ui,
    element: &web_sys::HtmlElement,
    event: &web_sys::KeyboardEvent,
) {
    match event.key().as_str() {
        "Escape" => {
            event.prevent_default();
            event.stop_propagation();
            close(ui, true);
        }
        "Tab" => close(ui, true),
        "ArrowDown" | "ArrowUp" | "Home" | "End" => {
            event.prevent_default();
            event.stop_propagation();
            let Ok(items) = element.query_selector_all("[role=menuitem]") else {
                return;
            };
            let len = items.length();
            let Some(last) = len.checked_sub(1) else {
                return;
            };
            let active = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.active_element());
            let current = (0..len)
                .find(|&index| {
                    items
                        .item(index)
                        .is_some_and(|item| active.as_ref().is_some_and(|focused| item.is_same_node(Some(focused))))
                })
                .unwrap_or(0);
            let next = match event.key().as_str() {
                "Home" => 0,
                "End" => last,
                "ArrowUp" => current.checked_sub(1).unwrap_or(last),
                _ => current.checked_add(1).filter(|index| *index < len).unwrap_or(0),
            };
            if let Some(item) = items
                .item(next)
                .and_then(|item| item.dyn_into::<web_sys::HtmlElement>().ok())
                && item.focus().is_err()
            {
                browser_warning("Browser focus unavailable");
            }
        }
        _ => {}
    }
}

/// Private `Popup` builder and its mount call.
// CLIPPY-LOCAL V309 — Popup has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Popup has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V310 — TypedBuilder emits an uninhabited missing-prop marker for Popup.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Popup"
)]
// CLIPPY-LOCAL V311 — Leptos rebinds the Popup props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Popup props while unpacking the generated builder"
)]
mod popup_view {
    use super::*;
    #[component]
    /// Returns the reactive popup for `ui`'s current menu, or no menu content when closed.
    fn Popup(
        /// Shared popup identity, pointer state and guarded widget-action reducer.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V306 — MenuContents has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "MenuContents has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V307 — TypedBuilder emits an uninhabited missing-prop marker for MenuContents.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for MenuContents"
        )]
        // CLIPPY-LOCAL V308 — Leptos rebinds the MenuContents props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the MenuContents props while unpacking the generated builder"
        )]
        {
            #[component]
            /// Returns measured popup content for captured `menu` in `ui`, with guarded deferred positioning/focus and
            /// reducer actions. Invalid viewport/menu measurements close it; disposed/stale callbacks do not restore
            /// focus into a replacement menu.
            fn MenuContents(
                /// Shared popup identity, pointer state and guarded widget-action reducer.
                ui: Ui,
                /// Captured menu identity, target/action authority and viewport anchor.
                menu: Menu,
            ) -> impl IntoView {
                let node = NodeRef::<html::Div>::new();
                let position = RwSignal::new(None::<(f64, f64)>);
                let target = menu.actions.target();
                let name = menu
                    .actions
                    .widgets()
                    .iter()
                    .find(|widget| widget.0 == target)
                    .map_or_default(|widget| widget.1.clone());
                let actions = StoredValue::new(menu.actions);
                let accessible_name = format!("Actions for {name} widget");
                let effect = Effect::new(move |_| {
                    if node.get().is_none() {
                        return;
                    }
                    request_animation_frame(move || {
                        let Some(Some(element)) = node.try_get_untracked() else {
                            return;
                        };
                        let Some(window) = web_sys::window() else {
                            return;
                        };
                        let bounds = element.get_bounding_client_rect();
                        // Root client dimensions exclude scrollbars; innerWidth includes
                        // them and can position the right edge underneath the scrollbar.
                        let viewport = window
                            .document()
                            .and_then(|document| document.document_element())
                            .map(|root| (f64::from(root.client_width()), f64::from(root.client_height())));
                        let fitted = viewport.and_then(|screen_size| {
                            menu_position(menu.anchor, (bounds.width(), bounds.height()), screen_size)
                        });
                        if position.try_set(fitted).is_some() {
                            return;
                        }
                        if fitted.is_none() {
                            close(&ui, true);
                            return;
                        }
                        // Reactive visibility applies after this callback. Focusing a
                        // still-hidden child is ignored by browsers. The next boundary
                        // also checks mount/lifetime so a closed menu cannot steal focus.
                        request_animation_frame(move || {
                            let Some(Some(mounted_element)) = node.try_get_untracked() else {
                                return;
                            };
                            if ui.menu.try_with_untracked(|menu_state| {
                                menu_state
                                    .as_ref()
                                    .is_some_and(|current_menu| current_menu.actions.target() == target)
                            }) != Some(true)
                            {
                                return;
                            }
                            // ARIA menu items with aria-disabled remain focusable.
                            if let Ok(Some(first)) = mounted_element.query_selector("[role=menuitem]")
                                && let Some(first_control) = first.dyn_ref::<web_sys::HtmlElement>()
                                && first_control.focus().is_err()
                            {
                                browser_warning("Browser focus unavailable");
                            }
                        });
                    });
                });
                on_cleanup(move || effect.stop());
                // CLIPPY-LOCAL V129 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for MenuContents (6 tags)"
                )]
                {
                    view! {
                            <div class="widget-menu-backdrop" on:pointerdown=move |event| { event.prevent_default(); event.stop_propagation(); close(&ui, true); }
                                on:contextmenu=move |event| { event.prevent_default(); close(&ui, true); }></div>
                            <div node_ref=node class="widget-menu" role="menu" aria-label=accessible_name
                                style=move ||position.get().map_or_else(|| "visibility:hidden;left:0;top:0".into(), |(x,y)|format!("left:{x}px;top:{y}px"))
                                on:keydown=move |event| { if let Some(mounted_root)=node.get_untracked() { keyboard(&ui, &mounted_root, &event); } }
                                on:contextmenu=move |event|event.prevent_default()>
                                <div class="widget-menu-title" role="presentation"><span>{name}</span><small>{format!("#{target}")}</small></div>
                                {[(Direction::Left,"\u{2190}","Move left"),(Direction::Right,"\u{2192}","Move right"),(Direction::Up,"\u{2191}","Move up"),(Direction::Down,"\u{2193}","Move down")].into_iter().map(move |(direction,icon,label)|{
                    // CLIPPY-LOCAL V130 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for MenuContents (2 tags)")]
                    { view!{
                                    <button role="menuitem" tabindex="-1" aria-disabled=move ||ui.editor.with(|editor|!actions.with_value(|current_actions|current_actions.can_move(editor,direction))).to_string()
                                        on:click=move |_|actions.with_value(|current_actions|move_widget(&ui,current_actions,direction))><span aria-hidden="true">{icon}</span>{label}</button>
                                } }
                    }).collect_view()}
                                <div role="separator"></div>
                                <button class="danger-text" role="menuitem" tabindex="-1" on:click=move |_|{
                                    if !ui.canvas_current() {return;}
                                    close(&ui,false);
                                    actions.with_value(|current_actions|{ui.confirm_feedback(ui.run(|editor|current_actions.delete(editor)));});
                                    let next=ui.editor.with_untracked(|editor|editor.editing_config().widgets.iter().find(|widget|widget.view==editor.selection().view).map(|widget|widget.id));
                                    focus_target(&ui,next);
                                }><span aria-hidden="true">"×"</span>"Delete widget"</button>
                                {actions.with_value(|current_actions| (current_actions.widgets().len()>1).then(||{
                    // CLIPPY-LOCAL V131 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for MenuContents (2 tags)")]
                    { view!{
                                    <div role="separator"></div><div class="widget-menu-caption" role="presentation">"WIDGETS AT THIS POINT"</div>
                                    {current_actions.widgets().iter().map(|item|{let widget_id=item.0;let text=format!("Select {} #{widget_id}",item.1);{
                    // CLIPPY-LOCAL V132 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for MenuContents (2 tags)")]
                    { view!{
                                        <button role="menuitem" tabindex="-1" class:current=widget_id==target on:click=move |_|{
                                            if !ui.canvas_current() {return;}
                                            close(&ui,false);
                                            actions.with_value(|captured|{let mut selection=captured.clone();ui.confirm_feedback(ui.run(|editor|selection.select(editor,widget_id)));});
                                            focus_target(&ui,Some(widget_id));
                                        }><span aria-hidden="true">{if widget_id==target{"\u{2713}"}else{"\u{25a7}"}}</span>{text}</button>
                                    } }
                    }}).collect_view()}
                                } }
                    }))}
                            </div>
                        }
                }
            }

            view! { {move || ui.menu.get().map(|menu| view! { <MenuContents ui menu/> })} }
        }
    }

    /// Return the Popup view with `ui` bound to this mount.
    pub(in super::super) fn popup(ui: &Ui) -> impl IntoView + use<> {
        view! { <Popup ui=*ui/> }
    }
}
pub(super) use self::popup_view::popup;
