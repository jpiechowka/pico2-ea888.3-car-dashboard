//! Advanced controls use the same candidate reducer and shared validator.
use super::{
    Band,
    Callback,
    Choice,
    ClassAttribute as _,
    ColorField,
    Edit,
    Editor,
    ElementChild as _,
    FieldId,
    FieldToken,
    For,
    IgnitionWarningPresentation,
    IntoView,
    JsCast as _,
    LimitMode,
    OnAttribute as _,
    PeakSelection,
    Priority,
    RawField,
    Readout,
    ReferenceMode,
    Secondary,
    Set as _,
    Show,
    Signal,
    TextField,
    Toggle,
    Ui,
    WidgetChannel,
    WidgetField,
    With as _,
    WithUntracked as _,
    choices,
    component,
    fields,
    view,
};

#[derive(Clone, Copy)]
/// Typed widget setting family routed through one validated update adapter.
enum Setting {
    /// Primary unit/readout, synchronized with the legacy AFR display flag.
    Readout,
    /// Optional fixed boost companion unit.
    Secondary,
    /// Peak marker selection: off, maximum or minimum.
    Peak,
    /// Reference marker mode, retaining its stored manual value.
    Reference,
    /// Warning ordering priority, independent of qualification.
    Priority,
    /// Global warning message or one line for every affected ignition cylinder.
    IgnitionWarning,
}

/// Private `DisplayControls` builder and its mount call.
// CLIPPY-LOCAL V165 — DisplayControls has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "DisplayControls has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V166 — TypedBuilder emits an uninhabited missing-prop marker for DisplayControls.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for DisplayControls"
)]
// CLIPPY-LOCAL V167 — Leptos rebinds the DisplayControls props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the DisplayControls props while unpacking the generated builder"
)]
mod display_controls_view {
    use super::*;
    /// Returns readout and smoothing controls for widget `id` in `ui`, retaining canonical
    /// thresholds/history while changing presentation.
    /// The keyed `channel` belongs to the mounted widget ID.
    #[component]
    fn DisplayControls(
        /// Shared candidate editor and guarded widget/raw repair adapters.
        ui: Ui,
        /// Stable widget ID resolved through current selection or candidate inspection authority.
        id: u16,
        /// Captured channel of the keyed widget.
        channel: WidgetChannel,
    ) -> impl IntoView {
        // CLIPPY-LOCAL V162 — Preset has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "Preset has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V163 — TypedBuilder emits an uninhabited missing-prop marker for Preset.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for Preset"
        )]
        // CLIPPY-LOCAL V164 — Leptos rebinds the Preset props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the Preset props while unpacking the generated builder"
        )]
        {
            /// Returns a preset selector for raw `field` in `ui` with `label` and value/label
            /// `options`. Unknown current text selects Custom, which focuses/selects the raw input
            /// without changing it; preset values use current raw repair authority.
            #[component]
            fn Preset(
                /// Shared candidate editor and guarded widget/raw repair adapters.
                ui: Ui,
                /// Raw parser target receiving preset text or focus for custom repair.
                field: RawField,
                /// Visible preset selector label.
                label: &'static str,
                /// Ordered serialized text and display-label pairs; Custom is appended automatically.
                options: Vec<(String, String)>,
            ) -> impl IntoView {
                let known = options.iter().map(|choice| choice.0.clone()).collect::<Vec<_>>();
                let mut choices_list = options;
                choices_list.push(("custom".into(), "Custom (edit below)".into()));
                view! { <Choice ui label dynamic_id=Signal::derive(move || ui.editor.with(|editor| FieldId::Raw(field).preset(editor).unwrap_or_else(|_|format!("{}-preset",fields::field_id(field))))) repair_invalid_draft=true options=choices_list value=Signal::derive(move ||{
                        let raw=ui.editor.with(|editor|fields::raw_value(editor,field));
                        if known.contains(&raw) {raw}else{"custom".into()}
                    }) on_change=Callback::new(move |(token,value):(FieldToken,String)|{
                        if value!="custom" {fields::preset_raw(&ui,token,field,value);return;}
                if let Some(input)=web_sys::window().and_then(|window|window.document()).and_then(|document|document.get_element_by_id(&ui.raw_dom(field))).and_then(|element|element.dyn_into::<web_sys::HtmlInputElement>().ok()){if input.focus().is_err() { super::super::browser_warning("Browser focus unavailable"); }input.select();}
                    })/> }
            }

            // CLIPPY-LOCAL V001 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for DisplayControls (4 tags)"
            )]
            {
                view! {

                    {widget_choice(&ui,id,channel,"Primary readout",Setting::Readout)}
                    <Show when=move ||channel==WidgetChannel::Boost || (channel.scalar().is_none() && ui.inspection_active())>
                        {widget_choice(&ui,id,channel,"Secondary boost unit",Setting::Secondary)}
                        <p class="hint">"Follow dashboard uses the physical or preview bar / PSI toggle. Fixed bar, PSI and kPa stay fixed. An equal primary and secondary unit is shown once."</p>
                    </Show>
                    <Show when=move ||channel==WidgetChannel::Lambda><p class="hint">"AFR = lambda \u{d7} the Fuel & AFR assumption, never measured fuel composition or ECU requested AFR. Lambda and AFR share the same prepared current reading."</p></Show>
                    <Show when=move ||channel.scalar().is_some() && ui.widget(id).is_some_and(|widget|!widget.capabilities().secondary)><p class="hint">"A compact 1 \u{d7} 1 gauge shows one readout. Secondary boost units and the AFR companion return at 2 \u{d7} 1 or 2 \u{d7} 2; stored choices are retained."</p></Show>
                    <Show when=move ||channel.scalar().is_none()><p class="hint">"Four cylinders: 1 / 2 above 3 / 4, in every size. Signed correction degrees; RET means the fresh raw value is negative. OK means no negative correction in this sample, not engine health. Status + number shows both together, including OK 0.0\u{b0}. Missing, stale or faulted samples never show OK. Studio and firmware Demo use synthetic values; vehicle acquisition is unavailable. Gauges, history, smoothing and secondary units are unsupported."</p></Show>
                    <Show when=move ||channel.scalar().is_some() || ui.inspection_active()>
                    <Preset ui field=RawField::Widget(id,WidgetField::SmoothingMilliseconds) label="Current-value smoothing" options=choices(&[("0","Off"),("250","Gentle \u{b7} 250 ms"),("750","Strong \u{b7} 750 ms")])/>
                    <TextField ui field=RawField::Widget(id,WidgetField::SmoothingMilliseconds) label="Smoothing time (ms)" hint="0 = Off; custom 50\u{2013}5000. Current number and gauge only; history, statistics, peaks and warning thresholds use raw canonical readings."/>
                    </Show>
                }
            }
        }
    }

    /// Return the `DisplayControls` view with `ui`, `id` and `channel` bound to this mount.
    pub(in super::super) fn display_controls(
        ui: &Ui,
        id: u16,
        channel: WidgetChannel,
    ) -> impl IntoView + use<> {
        view! { <DisplayControls ui=*ui id channel/> }
    }
}
pub(super) use self::display_controls_view::display_controls;

/// Private `GaugeControls` builder and its mount call.
// CLIPPY-LOCAL V171 — GaugeControls has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "GaugeControls has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V172 — TypedBuilder emits an uninhabited missing-prop marker for GaugeControls.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for GaugeControls"
)]
// CLIPPY-LOCAL V173 — Leptos rebinds the GaugeControls props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the GaugeControls props while unpacking the generated builder"
)]
mod gauge_controls_view {
    use super::*;
    /// Returns marker/reference/band controls for widget `id` in `ui`; inactive values
    /// remain retained and bounded for repair, and manual references are not ECU targets.
    /// The keyed `channel` belongs to the mounted widget ID.
    #[component]
    fn GaugeControls(
        /// Shared candidate editor and guarded widget/raw repair adapters.
        ui: Ui,
        /// Stable widget ID resolved through current selection or candidate inspection authority.
        id: u16,
        /// Captured channel of the keyed widget.
        channel: WidgetChannel,
    ) -> impl IntoView {
        // CLIPPY-LOCAL V168 — BandControls has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "BandControls has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V169 — TypedBuilder emits an uninhabited missing-prop marker for BandControls.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for BandControls"
        )]
        // CLIPPY-LOCAL V170 — Leptos rebinds the BandControls props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the BandControls props while unpacking the generated builder"
        )]
        {
            /// Returns up to three band editors for widget `id` in `ui`. Add proposes the next
            /// channel-domain third from the last maximum and applies only a valid bounded Band;
            /// removal and raw repairs use shared reducer validation without silently dropping bands.
            #[component]
            fn BandControls(
                /// Shared candidate editor and guarded widget/raw repair adapters.
                ui: Ui,
                /// Stable widget ID resolved through current selection or candidate inspection authority.
                id: u16,
            ) -> impl IntoView {
                // CLIPPY-LOCAL V003 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for BandControls (2 tags)"
                )]
                {
                    view! {
                            <details open=true class="palette-panel"><summary>"Gauge bands"</summary>
                                <p class="hint">"Up to three ordered, non-overlapping intervals in canonical units; touching endpoints are allowed. Colours need 3:1 contrast with the track. Labels appear at 2 × 2; smaller gauges retain them."</p>
                                <For each=move ||ui.widget(id).map_or_default(|widget|(0_u8..).zip(widget.advanced.bands()).map(|(index,_)|index).collect::<Vec<_>>()) key=|current_index|*current_index children=move |current_index|{
                    // CLIPPY-LOCAL V004 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for BandControls (4 tags)")]
                    { view!{
                                    <fieldset><legend>{format!("Band {}",current_index.saturating_add(1))}</legend>
                                        <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::BandMinimum(current_index)) label="Band minimum"/><TextField ui field=RawField::Widget(id,WidgetField::BandMaximum(current_index)) label="Band maximum"/></div>
                                        <TextField ui field=RawField::Widget(id,WidgetField::BandLabel(current_index)) label="Band label" hint="0\u{2013}5 printable ASCII characters; empty is allowed"/>
                                        <ColorField ui field=RawField::Widget(id,WidgetField::BandColor(current_index)) label="Band colour"/>
                                        <button on:click=move |_|ui.apply(Edit::RemoveBand{id,index:current_index})>"Remove band"</button>
                                    </fieldset>
                                } }
                    }/>
                                <button disabled=move ||ui.widget(id).is_none_or(|widget|widget.advanced.bands().len()>=3 || (!widget.capabilities().bands() && !ui.invalid())) on:click=move |_|{
                                    let token=ui.editor.with_untracked(Editor::field_token);
                                    let Some(mut widget)=ui.widget(id) else {return;};
                                    let mut bands=widget.advanced.bands().to_vec();
                                    let (low,high)=widget.channel.domain();
                                    let min=bands.last().map_or(low,|previous_band|previous_band.max);
                                    let Ok(band)=Band::new(min,(min+(high-low)/3.).min(high),widget.colors.gauge,"") else {
                                        ui.notice.set("Cannot add a band at the current upper bound.".into());
                                        return;
                                    };
                                    bands.push(band);
                                    if let Err(issue)=widget.advanced.set_bands(&bands) {
                                        ui.notice.set(super::super::error_text(super::super::EditorError::Validation(issue)));
                                        return;
                                    }
                                    ui.typed(token,Edit::UpdateWidget(widget));
                                }>"Add band"</button>
                            </details>
                        }
                }
            }

            // CLIPPY-LOCAL V002 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for GaugeControls (2 tags)"
            )]
            {
                view! {
                    <h3 class="subheading">"Peak & reference markers"</h3>
                    {widget_choice(&ui,id,channel,"Peak marker",Setting::Peak)}
                    <TextField ui field=RawField::Widget(id,WidgetField::PeakHoldMilliseconds) label="Peak hold (ms)" hint="100\u{2013}60000; default 750. At expiry the next fresh sample starts a new hold; stale/fault clears the marker."/>
                    {widget_choice(&ui,id,channel,"Reference marker",Setting::Reference)}
                    <TextField ui field=RawField::Widget(id,WidgetField::Reference) label="Manual reference (canonical units)" hint="Finite; when Manual is selected, use the channel domain. This is your reference, not an ECU target. Off/Zero retain a finite manual value."/>
                    <p class="hint">{move ||if ui.widget(id).is_some_and(|widget|widget.capabilities().markers()){"Markers clip to the gauge interior and never expand its scale. Zero uses actual zero when inside the scale."}else{"Peak, reference and bands are unavailable in Numeric style. Stored values remain bounded and editable for repair."}}</p>
                    <BandControls ui id/>
                }
            }
        }
    }

    /// Return the `GaugeControls` view with `ui`, `id` and `channel` bound to this mount.
    pub(in super::super) fn gauge_controls(
        ui: &Ui,
        id: u16,
        channel: WidgetChannel,
    ) -> impl IntoView + use<> {
        view! { <GaugeControls ui=*ui id channel/> }
    }
}
pub(super) use self::gauge_controls_view::gauge_controls;

/// Return the `WarningControls` view with `ui`, `id` and `channel` bound to this mount.
pub(super) fn warning_controls(
    ui: &Ui,
    id: u16,
    channel: WidgetChannel,
) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V174 — WarningControls has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "WarningControls has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V175 — TypedBuilder emits an uninhabited missing-prop marker for WarningControls.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for WarningControls"
    )]
    // CLIPPY-LOCAL V176 — Leptos rebinds the WarningControls props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the WarningControls props while unpacking the generated builder"
    )]
    {
        /// Returns window, priority, latch and snooze controls for widget `id` in `ui`.
        /// Invalid drafts expose high-bound repair fields; shared validation requires reachable
        /// onboard acknowledgement and canonical thresholds independent of presentation units.
        /// The keyed `channel` belongs to the mounted widget ID.
        #[component]
        fn WarningControls(
            /// Shared candidate editor and guarded widget/raw repair adapters.
            ui: Ui,
            /// Stable widget ID resolved through current selection or candidate inspection authority.
            id: u16,
            /// Captured channel of the keyed widget.
            channel: WidgetChannel,
        ) -> impl IntoView {
            // CLIPPY-LOCAL V005 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for WarningControls (5 tags)"
            )]
            {
                view! {
                    <Show when=move ||ui.widget(id).is_some_and(|widget|widget.channel==WidgetChannel::IgnitionRetard) || ui.inspection_active()>
                        {widget_choice(&ui,id,channel,"Ignition warning popup",Setting::IgnitionWarning)}
                        <Show when=move ||ui.widget(id).is_some_and(|item|item.channel==WidgetChannel::IgnitionRetard)><p class="hint">"All four cylinders share this message and signed-degree thresholds. Trigger is strictly below the configured value; clear is at or above its value. Both limits may be zero. RET in the widget still means any raw negative value, independently of the warning threshold. Choose one global message or separate lines for the affected cylinders. Only fresh qualified samples can activate a warning; vehicle data is unavailable."</p></Show>
                    </Show>
                    <Show when=move ||ui.invalid() || ui.widget(id).is_some_and(|widget|matches!(widget.warning.mode,LimitMode::OutsideWindow|LimitMode::InsideWindow))>
                        <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::WarningTriggerHigh) label="Trigger high"/><TextField ui field=RawField::Widget(id,WidgetField::WarningClearHigh) label="Clear high"/></div>
                        <p class="hint">"Outside: trigger low < clear low \u{2264} clear high < trigger high. Inside: clear low < trigger low \u{2264} trigger high < clear high. Selecting a window starts with channel-domain example bounds; configure your own thresholds."</p>
                    </Show>
                    {widget_choice(&ui,id,channel,"Warning priority",Setting::Priority)}
                    <Toggle ui repair_invalid_draft=true label="Latch until acknowledged and cleared" value=Signal::derive(move ||ui.widget(id).is_some_and(|widget|widget.warning.advanced.latch)) on_change=Callback::new(move |(token,value)|ui.update_widget(token,id,|widget|widget.warning.advanced.latch=value))/>
                    <TextField ui field=RawField::Widget(id,WidgetField::WarningSnoozeSeconds) label="Acknowledgment snooze (seconds)" hint="0 = Off; otherwise 5\u{2013}900. Acknowledgment suppresses attention for this time, preserving active/latch indication; a new episode interrupts snooze."/>
                    <p class="hint">"Enabled latch or snooze requires an onboard Dashboard button bound to Acknowledge warnings in Device controls. Stale latches retain LATCHED / DATA STALE; statistics reset does not acknowledge a warning."</p>
                    <p class="hint">{move ||ui.widget(id).map_or_default(|widget|{
                        let (low,high)=if widget.channel==WidgetChannel::Lambda{(0.,2.)}else{widget.channel.domain()};
                        format!("Threshold units: {} · canonical domain {} to {}. Display units and smoothing never change these thresholds.",match widget.channel{WidgetChannel::Boost=>"relative bar",WidgetChannel::Battery=>"volts",WidgetChannel::Lambda=>"lambda deviation",WidgetChannel::IgnitionRetard=>"signed degrees",WidgetChannel::Oil | WidgetChannel::Water | WidgetChannel::Dsg | WidgetChannel::Iat | WidgetChannel::Egt=>"\u{b0}C"},low,high)
                    })}</p>
                }
            }
        }

        view! { <WarningControls ui=*ui id channel/> }
    }
}

/// Private `WidgetChoice` builder and its mount call.
// CLIPPY-LOCAL V159 — WidgetChoice has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "WidgetChoice has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V160 — TypedBuilder emits an uninhabited missing-prop marker for WidgetChoice.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for WidgetChoice"
)]
// CLIPPY-LOCAL V161 — Leptos rebinds the WidgetChoice props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the WidgetChoice props while unpacking the generated builder"
)]
mod widget_choice_view {
    use super::{
        Callback,
        Choice,
        FieldToken,
        IgnitionWarningPresentation,
        IntoView,
        PeakSelection,
        Priority,
        Readout,
        ReferenceMode,
        Secondary,
        Setting,
        Signal,
        Ui,
        WidgetChannel,
        choices,
        component,
        view,
    };
    /// Returns `setting`'s selector for widget `id` in `ui` with visible `label`.
    /// Readouts filter by channel; inactive marker/secondary options remain repairable
    /// in invalid drafts.
    /// The keyed `channel` belongs to the mounted widget ID.
    #[component]
    fn WidgetChoice(
        /// Shared candidate editor and guarded widget/raw repair adapters.
        ui: Ui,
        /// Stable widget ID resolved through current selection or candidate inspection authority.
        id: u16,
        /// Captured channel of the keyed widget.
        channel: WidgetChannel,
        /// Visible selector label and field-registry binding label.
        label: &'static str,
        /// Advanced widget setting family read and updated by this selector.
        setting: Setting,
    ) -> impl IntoView {
        let readouts = [
            Readout::Celsius,
            Readout::Fahrenheit,
            Readout::FollowBoost,
            Readout::Bar,
            Readout::Psi,
            Readout::Kpa,
            Readout::Volts,
            Readout::Lambda,
            Readout::Afr,
            Readout::LambdaAndAfr,
            Readout::IgnitionNumeric,
            Readout::IgnitionStatus,
            Readout::IgnitionStatusAndNumber,
        ];
        let options = match setting {
            Setting::Readout => {
                readouts
                    .into_iter()
                    .filter(|readout| readout.compatible_widget(channel))
                    .map(|readout| {
                        (
                            format!("{readout:?}"),
                            match readout {
                                Readout::Celsius => "Celsius (\u{b0}C)",
                                Readout::Fahrenheit => "Fahrenheit (\u{b0}F)",
                                Readout::FollowBoost => "Follow dashboard bar / PSI button",
                                Readout::Bar => "Fixed bar",
                                Readout::Psi => "Fixed PSI",
                                Readout::Kpa => "Fixed kPa",
                                Readout::Volts => "Volts",
                                Readout::Lambda => "Lambda",
                                Readout::Afr => "AFR estimate",
                                Readout::LambdaAndAfr => "Lambda + AFR estimate",
                                Readout::IgnitionNumeric => "Numeric \u{b7} signed degrees",
                                Readout::IgnitionStatus => "Status \u{b7} OK / RET",
                                Readout::IgnitionStatusAndNumber => "Status + number \u{b7} RET \u{2212}2.5\u{b0}",
                            }
                            .to_owned(),
                        )
                    })
                    .collect()
            }
            Setting::Secondary => choices(&[("None", "None"), ("Bar", "bar"), ("Psi", "PSI"), ("Kpa", "kPa")]),
            Setting::Peak => choices(&[("Off", "Off"), ("Maximum", "Maximum"), ("Minimum", "Minimum")]),
            Setting::Reference => choices(&[("Off", "Off"), ("Zero", "Zero"), ("Manual", "Manual reference")]),
            Setting::Priority => {
                choices(&[
                    ("Low", "Low"),
                    ("Normal", "Normal"),
                    ("High", "High"),
                    ("Critical", "Critical"),
                ])
            }
            Setting::IgnitionWarning => {
                choices(&[
                    ("Global", "One warning for any cylinder"),
                    ("CylinderLines", "Separate affected-cylinder lines"),
                ])
            }
        };
        let value = Signal::derive(move || {
            ui.widget(id).map_or_default(|widget| {
                match setting {
                    Setting::Readout => format!("{:?}", widget.advanced.readout),
                    Setting::Secondary => format!("{:?}", widget.advanced.secondary),
                    Setting::Peak => format!("{:?}", widget.advanced.peak_mode),
                    Setting::Reference => format!("{:?}", widget.advanced.reference_mode),
                    Setting::Priority => format!("{:?}", widget.warning.advanced.priority),
                    Setting::IgnitionWarning => format!("{:?}", widget.advanced.ignition_warning),
                }
            })
        });
        view! { <Choice ui label value options repair_invalid_draft=true
            disabled_values=Signal::derive(move ||if matches!(setting,Setting::Readout) && !ui.invalid() && ui.widget(id).is_some_and(|widget|!widget.capabilities().secondary) {vec!["LambdaAndAfr".into()]}else{Vec::new()})
            disabled=Signal::derive(move || !ui.invalid() && ui.widget(id).is_some_and(|widget| match setting {
                Setting::Secondary=>!widget.capabilities().secondary,
                Setting::Peak | Setting::Reference=>!widget.capabilities().markers(),
                Setting::Readout | Setting::Priority | Setting::IgnitionWarning=>false,
            }))
            on_change=Callback::new(move |(token,selected_value):(FieldToken,String)|ui.update_widget(token,id,|widget| match setting {
                Setting::Readout=>if let Some(readout)=readouts.into_iter().find(|readout_choice|format!("{readout_choice:?}")==selected_value){widget.advanced.readout=readout;widget.display.afr=readout.includes_afr().into();},
                Setting::Secondary=>widget.advanced.secondary=match selected_value.as_str(){"Bar"=>Secondary::Bar,"Psi"=>Secondary::Psi,"Kpa"=>Secondary::Kpa,_=>Secondary::None},
                Setting::Peak=>widget.advanced.peak_mode=match selected_value.as_str(){"Maximum"=>PeakSelection::Maximum,"Minimum"=>PeakSelection::Minimum,_=>PeakSelection::Off},
                Setting::Reference=>widget.advanced.reference_mode=match selected_value.as_str(){"Zero"=>ReferenceMode::Zero,"Manual"=>ReferenceMode::Manual,_=>ReferenceMode::Off},
                Setting::Priority=>widget.warning.advanced.priority=match selected_value.as_str(){"Low"=>Priority::Low,"High"=>Priority::High,"Critical"=>Priority::Critical,_=>Priority::Normal},
                Setting::IgnitionWarning=>widget.advanced.ignition_warning=match selected_value.as_str(){"CylinderLines"=>IgnitionWarningPresentation::CylinderLines,_=>IgnitionWarningPresentation::Global},
            }))/>
        }
    }

    /// Return the `label` selector for `setting` for widget `id` and `channel` in `ui`.
    pub(super) fn widget_choice(
        ui: &Ui,
        id: u16,
        channel: WidgetChannel,
        label: &'static str,
        setting: Setting,
    ) -> impl IntoView + use<> {
        view! { <WidgetChoice ui=*ui id channel label setting/> }
    }
}
use self::widget_choice_view::widget_choice;
