//! D2 controls retain inactive settings and use shared bounded validation.
use super::{
    Callback,
    Choice,
    ClassAttribute as _,
    ColorField,
    Edit,
    ElementChild as _,
    FieldKey,
    FieldToken,
    IntoAny as _,
    IntoView,
    LedField,
    LedPatternKind,
    LedSettings,
    RawField,
    Registry,
    Signal,
    TargetOwner,
    TextField,
    Toggle,
    Ui,
    With as _,
    WithUntracked as _,
    choices,
    component,
    view,
};

/// Copies current LED settings from `ui`, applies `mutate`, then submits the whole value
/// with captured `token`; the typed reducer rejects stale authority or invalid settings.
fn change(
    ui: &Ui,
    token: FieldToken,
    mutate: impl FnOnce(&mut LedSettings),
) {
    let mut settings = ui.editor.with_untracked(|editor| editor.editing_config().led);
    mutate(&mut settings);
    ui.typed(token, Edit::SetLed(settings));
}

/// Private `LedPanel` builder and its mount call.
// CLIPPY-LOCAL V267 — LedPanel has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "LedPanel has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V268 — TypedBuilder emits an uninhabited missing-prop marker for LedPanel.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for LedPanel"
)]
// CLIPPY-LOCAL V269 — Leptos rebinds the LedPanel props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the LedPanel props while unpacking the generated builder"
)]
mod led_panel_view {
    use super::*;
    /// Returns LED policy controls in `ui`, using shared validation and retained invalid
    /// repairs. Text explains completed-presentation synchronization and off-screen policy;
    /// these controls do not access GPIO or establish physical LED behavior.
    #[component]
    fn LedPanel(
        /// Shared accepted/candidate LED policy and guarded editing authority.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V264 — Pattern has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "Pattern has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V265 — TypedBuilder emits an uninhabited missing-prop marker for Pattern.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for Pattern"
        )]
        // CLIPPY-LOCAL V266 — Leptos rebinds the Pattern props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the Pattern props while unpacking the generated builder"
        )]
        {
            /// Returns `ui`'s pattern controls; `warning` selects warning rather than normal state.
            ///
            /// Inactive timing remains bounded and repairable. Erasing this static fieldset
            /// keeps two sets of nested field builders out of the parent panel's Wasm frame.
            #[component]
            fn Pattern(
                /// Shared accepted/candidate LED policy and guarded editing authority.
                ui: Ui,
                /// True edits warning policy; false edits normal operation policy.
                warning: bool,
            ) -> impl IntoView {
                let pattern = move || {
                    ui.editor.with(|editor| {
                        if warning {
                            editor.editing_config().led.warning
                        } else {
                            editor.editing_config().led.normal
                        }
                    })
                };
                {
        // CLIPPY-LOCAL V090 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Pattern (2 tags)")]
        { view! {
                <fieldset><legend>{if warning{"Warning indicator"}else{"Normal indicator"}}</legend>
                    <Choice ui repair_invalid_draft=true label="Pattern" id=Registry::dom_id(FieldKey::LedPattern,TargetOwner::Led(warning)) accessible_label=if warning{"Warning LED pattern".into()}else{"Normal LED pattern".into()}
                        value=Signal::derive(move ||format!("{:?}",pattern().kind)) options=choices(&[("Off","Off"),("Solid","Solid"),("Blink","Blink"),("Breathe","Breathe")])
                        on_change=Callback::new(move |(token,value):(FieldToken,String)|change(&ui,token,|settings|{
                            let selected_pattern=if warning{&mut settings.warning}else{&mut settings.normal};
                            selected_pattern.kind=match value.as_str(){"Off"=>LedPatternKind::Off,"Blink"=>LedPatternKind::Blink,"Breathe"=>LedPatternKind::Breathe,_=>LedPatternKind::Solid};
                        }))/>
                    <ColorField ui field=RawField::Led{warning,field:LedField::Color} label=if warning{"Warning LED colour"}else{"Normal LED colour"}/>
                    <TextField ui field=RawField::Led{warning,field:LedField::Brightness} label=if warning{"Warning LED brightness (%)"}else{"Normal LED brightness (%)"} hint="0\u{2013}100; zero and black explicitly turn this selected pattern dark. LED colours have no text-contrast requirement."/>
                    <TextField ui field=RawField::Led{warning,field:LedField::Period} label=if warning{"Warning LED period (ms)"}else{"Normal LED period (ms)"} hint="200\u{2013}10000; retained and bounded for every pattern" disabled=Signal::derive(move ||!ui.invalid() && (matches!(pattern().kind,LedPatternKind::Off|LedPatternKind::Solid) || (warning && pattern().kind==LedPatternKind::Blink && ui.editor.with(|editor| editor.editing_config().led.sync_warning_blink))))/>
                    <TextField ui field=RawField::Led{warning,field:LedField::OnPercent} label=if warning{"Warning LED on-time (%)"}else{"Normal LED on-time (%)"} hint="10\u{2013}90; independent Blink only. Inactive values stay stored and bounded." disabled=Signal::derive(move ||!ui.invalid() && (pattern().kind!=LedPatternKind::Blink || (warning && ui.editor.with(|editor| editor.editing_config().led.sync_warning_blink))))/>
                </fieldset>
            } }
        }.into_any()
            }

            // CLIPPY-LOCAL V091 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for LedPanel (3 tags)"
            )]
            {
                view! {
                    <div class="settings-content"><div class="settings-copy"><h3>"An indicator for each moment."</h3>
                        <p>"Normal and warning colours, brightness and timing are independent. Warning Off stays dark while that warning is selected."</p>
                        <p class="hint">"Synchronized warning Blink follows the warning phase actually displayed. With no visible popup, enabled background warnings use stored independent timing. Completed presentation determines selection."</p>
                        <Toggle ui repair_invalid_draft=true label="Reduced motion" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().reduced_motion)) on_change=Callback::new(move |(token,value)|ui.typed(token,Edit::SetReducedMotion(value)))/>
                        <p class="hint">"Reduced motion removes decorative interpolation and makes Breathe solid. Explicit warning Blink keeps its timing; choose Solid or Off to remove it."</p>
                    </div><div class="settings-form">
                        <Pattern ui warning=false/><Pattern ui warning=true/>
                        <Toggle ui repair_invalid_draft=true label="Synchronize warning Blink with popup" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().led.sync_warning_blink)) on_change=Callback::new(move |(token,value)|change(&ui,token,|settings|settings.sync_warning_blink=value))/>
                        <Toggle ui repair_invalid_draft=true label="Indicate warnings during Dashboard feedback" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().led.during_feedback)) on_change=Callback::new(move |(token,value)|change(&ui,token,|settings|settings.during_feedback=value))/>
                        <Toggle ui repair_invalid_draft=true label="Indicate warnings on Debug" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().led.on_debug.enabled())) on_change=Callback::new(move |(token,value):(FieldToken, bool)|change(&ui,token,|settings|settings.on_debug=value.into()))/>
                        <Toggle ui repair_invalid_draft=true label="Indicate warnings on Logs" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().led.on_logs.enabled())) on_change=Callback::new(move |(token,value):(FieldToken, bool)|change(&ui,token,|settings|settings.on_logs=value.into()))/>
                        <Toggle ui repair_invalid_draft=true label="Allow warning indication with backlight off" value=Signal::derive(move ||ui.editor.with(|editor| editor.editing_config().led.backlight_off)) on_change=Callback::new(move |(token,value)|change(&ui,token,|settings|settings.backlight_off=value))/>
                        <p class="hint">"With the backlight off, this switch and the applicable Debug, Logs or feedback switch must both allow the warning. Source qualification, freshness and warning view scope still apply."</p>
                    </div></div>
                }
            }
        }
    }

    /// Return the `LedPanel` view with `ui` bound to this mount.
    pub(in super::super) fn led_panel(ui: &Ui) -> impl IntoView + use<> {
        view! { <LedPanel ui=*ui/> }
    }
}
pub(super) use self::led_panel_view::led_panel;
