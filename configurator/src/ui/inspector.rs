//! Widget, warning, fuel and source controls backed by revision-checked editor edits.

use dashboard_configurator::events::Severity;
use dashboard_configurator::geometry::first_free_placement;

use super::{
    AppearanceScope,
    AppearanceSession,
    AppearanceSource,
    Applicability,
    AriaAttributes as _,
    Blend,
    BlendBasis,
    Callback,
    Category,
    Channel,
    Choice,
    ClassAttribute as _,
    CollectView as _,
    ColorField,
    ColorPalette,
    ColorRole,
    Command,
    CompositionOrigin,
    DEFINITIONS,
    DefinitionId,
    DensityReference,
    DisplayOptions,
    Edit,
    Editor,
    ElementChild as _,
    Field,
    FieldToken,
    For,
    Fuel,
    FuelField,
    GaugeKind,
    Geometry,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    GraphRange,
    Group,
    GroupId,
    IntoView,
    LimitMode,
    MAX_WARNING_MESSAGE_BYTES,
    MAX_WIDGET_LABEL_BYTES,
    Notice,
    OnAttribute as _,
    Orientation,
    Poll,
    PresetError,
    PresetStatus,
    PresetStore,
    PropAttribute as _,
    RawField,
    Readout,
    Registry,
    Route,
    RwSignal,
    Set as _,
    Show,
    Signal,
    SourceField,
    Span,
    StorageFailure,
    StyleAttribute as _,
    TextField,
    Toggle,
    Ui,
    Update as _,
    WarningMode,
    WarningScope,
    WidgetChannel,
    WidgetField,
    With as _,
    WithUntracked as _,
    Workspace,
    advanced,
    choices,
    command_palette,
    component,
    definition,
    error_text,
    event_target,
    event_target_value,
    io,
    minimum_period,
    untrack_with_diagnostics,
    view,
    workspaces,
};

/// Reports `result` from an in-memory preset mutation through `ui` events and notice;
/// success still requires an explicit save or export.
fn preset_result(
    ui: &Ui,
    result: Result<(), PresetError>,
) {
    ui.event(&Notice {
        category: Category::Editor,
        severity: if result.is_ok() { Severity::Info } else { Severity::Warn },
        code: if result.is_ok() {
            "presets.changed"
        } else {
            "presets.rejected"
        },
        subject: Some("Appearance presets"),
        message: match result {
            Ok(()) => "Presets changed in memory; explicit save required",
            Err(error) => error.message(),
        }
        .into(),
    });
    ui.notice.set(match result {
        Ok(()) => "Presets changed in memory. Save presets or export a backup.".into(),
        Err(error) => error.message().into(),
    });
}
/// Changes the source snapshot and optional color override `palette` in `ui` to
/// `source`; rejected combinations leave the session unchanged and display the error.
fn choose_appearance(
    ui: &Ui,
    source: AppearanceSource,
    palette: Option<ColorPalette>,
) {
    let mut result = Ok(());
    ui.appearance.update(|session| result = session.choose(source, palette));
    if let Err(error) = result {
        ui.notice.set(error.message().into());
    }
}

/// Returns a `label` toggle for widget `id` in `handles`, reading with `get` and changing
/// display options with `set`. AFR changes also synchronize the advanced lambda readout.
fn flag(
    handles: &Ui,
    id: u16,
    label: &'static str,
    get: fn(&DisplayOptions) -> bool,
    set: fn(&mut DisplayOptions, bool),
) -> impl IntoView + use<> {
    let ui = *handles;
    view! { <Toggle ui label repair_invalid_draft=true value=Signal::derive(move || ui.widget(id).is_some_and(|widget|get(&widget.display)))
    on_change=Callback::new(move |(token,value)| ui.update_widget(token,id,|widget| {
        let previous_afr=widget.display.afr;
        set(&mut widget.display,value);
        if widget.channel == WidgetChannel::Lambda && widget.display.afr!=previous_afr {
            widget.advanced.readout=if widget.display.afr.enabled() {Readout::LambdaAndAfr}else{Readout::Lambda};
        }
    }))/> }
}

/// Moves widget `id` in `ui` before/after its nearest accepted same-view neighbor
/// according to `later`; missing widget or neighbor is a no-op.
fn reorder(
    ui: &Ui,
    id: u16,
    later: bool,
) {
    let destination = ui.editor.with_untracked(|editor| {
        let widgets = &editor.preview().config().widgets;
        let (old, current) = widgets.iter().enumerate().find(|entry| entry.1.id == id)?;
        let mut neighbors = widgets.iter().enumerate().filter(|entry| entry.1.view == current.view);
        if later {
            neighbors.find(|entry| entry.0 > old)
        } else {
            neighbors.rfind(|entry| entry.0 < old)
        }
        .map(|(index, _)| index)
    });
    if let Some(index) = destination {
        ui.apply(Edit::ReorderWidget { id, index });
    }
}

/// Returns the candidate ethanol blend in `ui`, or illustrative defaults when the
/// current fuel mode has no blend; this does not infer measured composition.
fn blend(ui: &Ui) -> Blend {
    ui.editor
        .with(|editor| editor.editing_config().fuel.blend().unwrap_or_else(Blend::illustrative))
}
/// Applies `mutate` once to the candidate/default blend in `ui`, then submits the complete
/// fuel edit under `token`; stale or invalid edits follow normal editor rejection.
fn edit_blend(
    ui: &Ui,
    token: FieldToken,
    mutate: impl FnOnce(&mut Blend),
) {
    let mut candidate = blend(ui);
    mutate(&mut candidate);
    ui.typed(token, Edit::SetFuel(Fuel::ethanol_blend(candidate)));
}

/// Private `Inspector` builder and its mount call.
// CLIPPY-LOCAL V240 — Inspector has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Inspector has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V241 — TypedBuilder emits an uninhabited missing-prop marker for Inspector.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Inspector"
)]
// CLIPPY-LOCAL V242 — Leptos rebinds the Inspector props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Inspector props while unpacking the generated builder"
)]
mod inspector_view {
    use super::*;
    /// Returns the Views inspector for `ui`, remounting widget fields when inspected ID
    /// or channel changes; empty selection retains appearance tools and placement guidance.
    #[component]
    fn Inspector(
        /// Shared selected/candidate objects and token-checked inspection/edit adapters.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V237 — WidgetInspector has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "WidgetInspector has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V238 — TypedBuilder emits an uninhabited missing-prop marker for WidgetInspector.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for WidgetInspector"
        )]
        // CLIPPY-LOCAL V239 — Leptos rebinds the WidgetInspector props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the WidgetInspector props while unpacking the generated builder"
        )]
        {
            /// Returns repairable layout, gauge, appearance and warning fields for widget `id`
            /// in `ui`; inactive invalid fields remain visible and all edits use editor admission.
            /// The parent captures the ID and channel together and remounts on either change.
            /// The keyed `channel` belongs to the mounted widget ID.
            #[component]
            fn WidgetInspector(
                /// Shared selected/candidate objects and token-checked inspection/edit adapters.
                ui: Ui,
                /// Stable widget ID resolved through current selection or candidate inspection authority.
                id: u16,
                /// Captured channel of the keyed widget.
                channel: WidgetChannel,
            ) -> impl IntoView {
                // CLIPPY-LOCAL V077 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for WidgetInspector (22 tags)"
                )]
                {
                    view! {
                            <div class="inspector-body">
                                <Group ui group=GroupId::Layout>
                                <TextField ui field=RawField::Widget(id,WidgetField::Label) label="Label" hint=format!("ASCII · 12 characters at 1×1, up to {MAX_WIDGET_LABEL_BYTES} at wider sizes")/>
                                <Choice ui layout=true label="Size" value=Signal::derive(move || ui.widget(id).map_or_default(|widget|match widget.placement.span { Span::OneByOne=>"1",Span::TwoByOne=>"2",Span::TwoByTwo=>"4" }.to_owned()))
                                    options=choices(&[("1","1 \u{d7} 1 \u{b7} compact"),("2","2 \u{d7} 1 \u{b7} wide"),("4","2 \u{d7} 2 \u{b7} large")])
                                    on_change=Callback::new(move |(token,value): (FieldToken,String)| { let span=match value.as_str(){"1"=>Span::OneByOne,"2"=>Span::TwoByOne,"4"=>Span::TwoByTwo,_=>return};ui.typed(token,Edit::ResizeWidget { id,span }); })/>
                                {move || {
                                    let widget=ui.widget(id);
                                    // Find can inspect another view without changing editor selection.
                                    // Missing candidate views expose only the retained coordinate.
                                    let geometry=ui.editor.with(|editor|Registry::with_candidate(editor,|config|widget.as_ref().and_then(|item|config.view_orientation(item.view)).map(Orientation::geometry)));
                                    let placement=widget.map(|item|item.placement);
                                    let axis=|count:u8, current:Option<u8>| { let mut options:Vec<_>=(0..count).map(|coordinate|(coordinate.to_string(),(u16::from(coordinate)+1).to_string())).collect(); if let Some(coordinate)=current.filter(|coordinate|*coordinate>=count){options.push((coordinate.to_string(),format!("{} (outside grid)",u16::from(coordinate)+1)));}options };
                                    // CLIPPY-LOCAL V078 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for WidgetInspector (1 tag)")]
                    { view!{<div class="field-pair">
                                    <Choice ui layout=true label="Column" value=Signal::derive(move ||ui.widget(id).map_or(String::new(),|candidate|candidate.placement.column.to_string())) options=axis(geometry.map_or(0,Geometry::columns),placement.map(|current_placement|current_placement.column))
                                        on_change=Callback::new(move |(token,value): (FieldToken,String)| {if let Ok(column)=value.parse::<u8>() {ui.place_widget(token,id,|column_placement|column_placement.column=column);}})/>
                                    <Choice ui layout=true label="Row" value=Signal::derive(move ||ui.widget(id).map_or(String::new(),|candidate|candidate.placement.row.to_string())) options=axis(geometry.map_or(0,Geometry::rows),placement.map(|current_placement|current_placement.row))
                                        on_change=Callback::new(move |(token,value): (FieldToken,String)| {if let Ok(row)=value.parse::<u8>() {ui.place_widget(token,id,|row_placement|row_placement.row=row);}})/>
                                    </div>} }
                                }}
                                </Group>
                                <Show when=move ||channel.scalar().is_some() || ui.inspection_active()>
                                <Group ui group=GroupId::Gauge>

                                <Choice ui repair_invalid_draft=true label="Gauge style" value=Signal::derive(move ||ui.widget(id).map_or_default(|widget|format!("{:?}",widget.gauge.kind)))
                                    options=GaugeKind::ALL.into_iter().map(|kind|(format!("{kind:?}"),kind.label().to_owned())).collect()
                                    on_change=Callback::new(move |(token,value):(FieldToken,String)|{if let Some(kind)=GaugeKind::ALL.into_iter().find(|kind|format!("{kind:?}")==value) {ui.update_widget(token,id,|widget|widget.gauge.kind=kind);}})/>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|!widget.gauge.kind.is_numeric()) || ui.editor.with(|editor|editor.widget_fields_need_repair(id,&[WidgetField::GaugeMinimum,WidgetField::GaugeMaximum],Field::GaugeRange))>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|widget.gauge.kind.is_numeric())><p class="hint">"Stored gauge limits remain visible to repair this edit. Numeric style does not use the gauge scale."</p></Show>
                                    <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::GaugeMinimum) label="Scale minimum"/><TextField ui field=RawField::Widget(id,WidgetField::GaugeMaximum) label="Scale maximum"/></div>
                                    <Toggle ui repair_invalid_draft=true label="Expand with observed values" value=Signal::derive(move ||ui.widget(id).is_some_and(|widget|widget.gauge.expand)) on_change=Callback::new(move |(token,value)|ui.update_widget(token,id,|widget|widget.gauge.expand=value))/>
                                    <p class="hint">"Limits use canonical units (boost in bar), at least 0.001 apart. Expansion lasts until statistics reset. Fixed scales clamp the indicator; numbers still show the actual reading."</p>
                                    <p class="hint">"Gauges replace history and trend. Average and extrema are available at 2 \u{d7} 2. Numeric-view preferences are preserved."</p>
                                </Show>
                                {advanced::gauge_controls(&ui, id, channel)}
                                </Group>
                                </Show>
                                <Group ui group=GroupId::Readout>
                                <TextField ui field=RawField::Widget(id,WidgetField::Decimals) label="Decimal places" hint="0\u{2013}3; units stay canonical in rules"/>
                                {advanced::display_controls(&ui, id, channel)}
                                </Group>
                                <Show when=move ||channel.scalar().is_some() || ui.inspection_active()>
                                <Group ui group=GroupId::HistoryStatistics>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|widget.capabilities().history) || ui.inspection_active()>
                                <span title="History keeps the last qualified reading in each of 60 timed buckets. Slow sensors can leave gaps; no values are backfilled. Faults can discard one preceding point to show a brief outage. This is a trend view, not a lossless waveform or peak recorder.">{flag(&ui,id,"History graph",|display|display.graph,|display,checked|display.graph=checked)}</span>
                                </Show>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|widget.supports_statistics()) || ui.inspection_active()>
                                {flag(&ui,id,"Average",|display|display.average,|display,checked|display.average=checked)}
                                {flag(&ui,id,"Minimum & maximum",|display|display.extrema,|display,checked|display.extrema=checked)}
                                </Show>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|widget.capabilities().history) || ui.inspection_active()>
                                {flag(&ui,id,"Trend arrow",|display|display.trend.enabled(),|display,checked|display.trend=checked.into())}
                                </Show>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|widget.capabilities().history) || ui.editor.with(|editor|editor.widget_fields_need_repair(id,&[WidgetField::GraphMinimum,WidgetField::GraphMaximum],Field::GraphRange))>
                                <Show when=move ||ui.widget(id).is_some_and(|widget|!widget.capabilities().history)><p class="hint">"Stored graph limits remain visible to repair this edit. This gauge style does not draw history."</p></Show>
                                <Choice ui repair_invalid_draft=true label="Graph range" value=Signal::derive(move ||ui.widget(id).map_or_default(|widget|if matches!(widget.display.graph_range,GraphRange::Auto){"auto"}else{"fixed"}.to_owned())) options=choices(&[("auto","Automatic"),("fixed","Fixed canonical range")])
                                    on_change=Callback::new(move |(token,value):(FieldToken,String)|ui.update_widget(token,id,|widget|widget.display.graph_range=if value=="fixed" {let(min,max)=widget.channel.domain();GraphRange::Fixed{min,max}}else{GraphRange::Auto}))/>
                                <Show when=move || ui.widget(id).is_some_and(|widget|matches!(widget.display.graph_range,GraphRange::Fixed{min: _, max: _}))>
                                    <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::GraphMinimum) label="Graph minimum"/><TextField ui field=RawField::Widget(id,WidgetField::GraphMaximum) label="Graph maximum"/></div>
                                </Show>
                                </Show>
                                <Show when=move ||channel.scalar().is_some()><button on:click=move |_|workspaces::open(&ui,Workspace::DataWarnings,GroupId::Channels)>"Open channel-shared history"</button></Show>
                                </Group>
                                </Show>
                                <Group ui group=GroupId::Appearance>
                                <details class="palette-panel"><summary>"Widget colours"</summary>
                                    <p class="hint">"Exact panel colours · #RRGGBB quantized to RGB565. Foregrounds need 3:1 contrast. Inactive roles stay stored for other styles; edit them here to keep future changes valid."</p>
                                    {ColorRole::ALL.into_iter().map(move |role|view! { <ColorField ui field=RawField::Widget(id,WidgetField::Color(role)) label=role.label()/> }).collect_view()}
                                    <p class="hint">"Gauge styles use indicator, track and ticks. Numeric uses history and trend. Compact gauges hide statistics. Warning colours apply to this tile and cycle-one popups; list warnings use the separate combined palette."</p>
                                </details>
                                </Group>
                                <Group ui group=GroupId::Warnings>

                                <Toggle ui repair_invalid_draft=true label="Enable warning" value=Signal::derive(move ||ui.widget(id).is_some_and(|widget|widget.warning.enabled)) on_change=Callback::new(move |(token,value)|ui.update_widget(token,id,|widget|widget.warning.enabled=value))/>
                                <Choice ui repair_invalid_draft=true label="Applies to" value=Signal::derive(move ||ui.widget(id).map_or_default(|widget|if widget.warning.applicability==Applicability::DemoOnly{"demo"}else{"vehicle"}.to_owned())) options=if channel.scalar().is_none(){choices(&[("demo","Demo only")])}else{choices(&[("demo","Demo only"),("vehicle","Vehicle and demo")])}
                                    on_change=Callback::new(move |(token,value):(FieldToken,String)|ui.update_widget(token,id,|widget|widget.warning.applicability=if value=="demo"{Applicability::DemoOnly}else{Applicability::VehicleAndDemo}))/>
                                <p class="hint">"Demo limits are examples. Vehicle thresholds are your own configuration; source and operating-context guards remain enforced."</p>
                                <Choice ui repair_invalid_draft=true label="Rule type" value=Signal::derive(move ||ui.widget(id).map_or_default(|widget|match widget.warning.mode {LimitMode::High=>"high",LimitMode::Low=>"low",LimitMode::LambdaDeviation=>"lambda",LimitMode::OutsideWindow=>"outside",LimitMode::InsideWindow=>"inside"}.to_owned()))
                                    options=if channel.scalar().is_none(){choices(&[("low","Below shared ignition threshold")])}else if channel==WidgetChannel::Lambda {choices(&[("lambda","Deviation from target lambda")])} else {choices(&[("high","High value"),("low","Low value"),("outside","Outside window"),("inside","Inside window")])}
                                    on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                                        let mode=match value.as_str(){"low"=>LimitMode::Low,"high"=>LimitMode::High,"outside"=>LimitMode::OutsideWindow,"inside"=>LimitMode::InsideWindow,_=>return};
                                        ui.typed(token,Edit::SetWarningMode{id,mode});
                                    })/>
                                <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::WarningTrigger) label="Trigger"/><TextField ui field=RawField::Widget(id,WidgetField::WarningClear) label="Clear"/></div>
                                <Show when=move || channel==WidgetChannel::Lambda || ui.editor.with(|editor|editor.widget_fields_need_repair(id,&[WidgetField::WarningLoad],Field::WarningLoad))>
                                    <Show when=move ||channel!=WidgetChannel::Lambda><p class="hint">"This stored load preference is shown for repair; this channel's rule does not use it."</p></Show>
                                    <TextField ui field=RawField::Widget(id,WidgetField::WarningLoad) label="Minimum load (%)" hint=if channel.scalar().is_none(){"Ignition uses no load gate; repair this stored value to 0."}else{"0\u{2013}100; required lambda context stays enforced"}/>
                                </Show>
                                <div class="field-pair"><TextField ui field=RawField::Widget(id,WidgetField::WarningOn) label="On dwell (ms)" hint="1\u{2013}30000"/><TextField ui field=RawField::Widget(id,WidgetField::WarningOff) label="Off dwell (ms)" hint="1\u{2013}30000"/></div>
                                {advanced::warning_controls(&ui, id, channel)}
                                <TextField ui field=RawField::Widget(id,WidgetField::WarningMessage) label="Warning message" hint=format!("1–{MAX_WARNING_MESSAGE_BYTES} ASCII characters; one line per warning")/>
                                <div class="field"><span>"Warning order within this view"</span><div class="field-pair">
                                    <button disabled=move ||ui.invalid() on:click=move |_|reorder(&ui,id,false)>"\u{2191} Earlier"</button>
                                    <button disabled=move ||ui.invalid() on:click=move |_|reorder(&ui,id,true)>"\u{2193} Later"</button>
                                </div></div>
                                </Group>
                                <Show when=move ||channel.scalar().is_some()><button on:click=move |_|{if let Some(scalar)=channel.scalar(){ui.source_channel.set(scalar);workspaces::open(&ui,Workspace::DataWarnings,GroupId::Sources);}}>"Open channel source & decoder"</button></Show>
                                <div class="widget-actions">
                                    <button disabled=move ||ui.invalid() on:click=move |_| {
                                        if let Some(widget)=ui.widget(id) {
                                            // Inspection does not select the widget's view.
                                            let placement=ui.editor.with_untracked(|editor|first_free_placement(editor.preview().config(),widget.view,widget.placement.span,None));
                                            if let Some(destination)=placement {ui.apply(Edit::DuplicateWidget{id,view:widget.view,placement: destination});}else{ui.notice.set("No free space for this size in the widget's view.".into());}
                                        }
                                    }>"Duplicate widget"</button>
                                    <button class="danger-text" disabled=move ||ui.layout_locked() on:click=move |_|ui.apply(Edit::DeleteWidget(id))>"Remove widget"</button>
                                </div>
                            </div>
                        }
                }
            }

            // CLIPPY-LOCAL V234 — AppearancePanel has both inherent and Leptos trait builder methods.
            #[expect(
                clippy::same_name_method,
                reason = "AppearancePanel has both inherent and Leptos trait builder methods"
            )]
            // CLIPPY-LOCAL V235 — TypedBuilder emits an uninhabited missing-prop marker for AppearancePanel.
            #[expect(
                clippy::empty_enums,
                reason = "TypedBuilder emits an uninhabited missing-prop marker for AppearancePanel"
            )]
            // CLIPPY-LOCAL V236 — Leptos rebinds the AppearancePanel props while unpacking the generated builder.
            #[expect(
                clippy::shadow_reuse,
                reason = "Leptos rebinds the AppearancePanel props while unpacking the generated builder"
            )]
            {
                /// Returns appearance preview and named-preset controls for `ui`. Frozen offers must
                /// still match the editor/session before apply; list mutations require explicit storage save.
                #[component]
                fn AppearancePanel(
                    /// Shared selected/candidate objects and token-checked inspection/edit adapters.
                    ui: Ui
                ) -> impl IntoView {
                    let name = RwSignal::new(String::new());
                    // CLIPPY-LOCAL V069 — The view macro qualifies its generated HTML paths.
                    #[expect(
                        clippy::absolute_paths,
                        reason = "Leptos emits absolute element constructors for AppearancePanel (16 tags)"
                    )]
                    {
                        view! {
                                <details class="appearance-tools"><summary>"Copy appearance and presets"</summary>
                                    <p class="hint">"Colors, gauge style, decimal precision and supported visibility only. Ranges, units, bands and warning rules stay as configured."</p>
                                    <label class="field"><span>"Appearance source"</span>
                                        <select id="studio-appearance-source" prop:value=move ||ui.appearance.with(|session|match session.source(){AppearanceSource::Selected=>"selected",AppearanceSource::Copied=>"copied",AppearanceSource::Preset(_)=>"preset"})
                                            on:change=move |event|{let source=match event_target_value(&event).as_str(){"selected"=>AppearanceSource::Selected,"copied"=>AppearanceSource::Copied,_=>return};let palette=ui.appearance.with_untracked(AppearanceSession::palette);choose_appearance(&ui,source,palette);}>
                                            <option value="selected">"Selected widget"</option><option value="copied">"Copied appearance"</option><option value="preset" disabled=true>"Named preset snapshot"</option>
                                        </select>
                                    </label>
                                    <label class="field"><span>"Color palette over this source"</span>
                                        <select prop:value=move ||ui.appearance.with(|session|match session.palette(){None=>"source",Some(ColorPalette::Default)=>"default",Some(ColorPalette::Monochrome)=>"mono",Some(ColorPalette::RedAccent)=>"red"})
                                            on:change=move |event|{let palette=match event_target_value(&event).as_str(){"default"=>Some(ColorPalette::Default),"mono"=>Some(ColorPalette::Monochrome),"red"=>Some(ColorPalette::RedAccent),_=>None};let source=ui.appearance.with_untracked(AppearanceSession::source);choose_appearance(&ui,source,palette);}>
                                            <option value="source">"Keep source colors"</option><option value="default">"Default color palette"</option><option value="mono">"High-contrast monochrome"</option><option value="red">"Red accent"</option>
                                        </select>
                                    </label>
                                    {move || {
                                        let stamp=ui.editor.with(Editor::stamp);
                                        let offer=command_palette::offer(&ui,stamp);
                                        let copy=Command::CopyAppearance;
                                        // CLIPPY-LOCAL V070 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (3 tags)")]
                        { view! {<div class="appearance-actions"><button disabled=move ||command_palette::availability(&ui,copy,stamp,&offer).is_some()
                                            on:click=move |_|{ui.confirm_feedback(command_palette::execute(&ui,copy,stamp,&offer));}>"Copy selected appearance"</button>
                                            {AppearanceScope::ALL.into_iter().map(move |scope|{let command=Command::ApplyAppearance(scope);{
                        // CLIPPY-LOCAL V071 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (1 tag)")]
                        { view!{<button id=scope.preview_control_id() disabled=move ||command_palette::availability(&ui,command,stamp,&offer).is_some()
                                                on:click=move |_|{ui.confirm_feedback(command_palette::execute(&ui,command,stamp,&offer));}>{format!("Preview: {}",scope.label())}</button>} }
                        }}).collect_view()}
                                            <p class="hint">{if offer.snapshot().is_none(){"Choose a clean selected widget, usable copied appearance or named preset."}else{"Preview shows all settings and omissions before Apply."}}</p>
                                        </div>} }
                                    }}
                                    {move ||ui.appearance.with(AppearanceSession::request).map(|request| {
                                        let stamp=ui.editor.with(Editor::stamp);
                                        let offer=command_palette::offer(&ui,stamp);
                                        let snapshot=request.snapshot();
                                        let result=ui.editor.with(|editor|editor.appearance_preview(request));
                                        let can_apply=result.as_ref().is_ok_and(|preview|preview.error.is_none()&&preview.changed);
                                        let description=match result {
                                            Ok(preview)=>format!("{} targets · {} omitted fields (history {}, average {}, extrema {}, trend {}). {}",preview.target_count,preview.omitted_fields,preview.omissions[0],preview.omissions[1],preview.omissions[2],preview.omissions[3],match preview.error {Some(error)=>error_text(error),None if !preview.changed=>"No changes".into(),None=>"Ready to Apply as one undo entry".into()}),
                                            Err(error)=>error_text(error),
                                        };
                                        // CLIPPY-LOCAL V072 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (8 tags)")]
                        { view!{<section id="studio-appearance-preview" class="appearance-preview" tabindex="-1" aria-label="Appearance preview">
                                            <h3>{format!("Appearance preview: {}",request.scope().label())}</h3>
                                            <p>{format!("{} · {} decimal places · history {} · average {} · extrema {} · trend {}",snapshot.gauge_style.label(),snapshot.decimals,if snapshot.graph{"On"}else{"Off"},if snapshot.average{"On"}else{"Off"},if snapshot.extrema{"On"}else{"Off"},if snapshot.trend.enabled(){"On"}else{"Off"})}</p>
                                            <h4>"Frozen colors represented by RGB565"</h4>
                                            <dl class="appearance-color-summary">{ColorRole::ALL.into_iter().map(move |role|{
                                                let hex=role.get(&snapshot.colors).hex().to_string();
                                                let swatch=format!("background-color:{hex}");
                                                // CLIPPY-LOCAL V073 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (5 tags)")]
                        { view!{<div><dt>{role.label()}</dt><dd><span class="appearance-swatch" aria-hidden="true" style=swatch></span><code>{hex}</code></dd></div>} }
                                            }).collect_view()}</dl>
                                            <p role="status">{description}</p>
                                            <p class="hint">"Gauges omit history and trend; compact gauges also omit average and extrema. Unsupported visibility stays unchanged. Every stored band must contrast with the new track; a conflict rejects the whole operation."</p>
                                            <div class="appearance-actions"><button class="primary" disabled=!can_apply on:click=move |_| {
                                                if !ui.appearance.with_untracked(|session|session.is_current(offer)&&session.request()==Some(request)){ui.notice.set("Appearance source changed; preview again".into());return;}
                                                if ui.run(|editor|editor.apply(Edit::ApplyAppearance(request))) {command_palette::close_appearance(&ui,request,&offer);}
                                            }>"Apply appearance"</button><button on:click=move |_|command_palette::close_appearance(&ui,request,&offer)>"Cancel preview"</button></div>
                                        </section>} }
                                    })}
                                    <h3>"Named appearance presets"</h3>
                                    <label class="field"><span>"Preset name"</span><input maxlength="32" prop:value=move ||name.get() on:input=move |event|{
                                        let input=event_target::<web_sys::HtmlInputElement>(&event);
                                        if let Some(text)=io::bounded_input(&input,32){name.set(text);}else{input.set_value(&name.get_untracked());ui.notice.set("Preset names are limited to 32 bytes".into());}
                                    }/><small>"1–32 printable ASCII bytes, including spaces; cannot be blank"</small></label>
                                    {move || {
                                        let stamp=ui.editor.with(Editor::stamp);let offer=command_palette::offer(&ui,stamp);
                                        // CLIPPY-LOCAL V074 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (1 tag)")]
                        { view!{<button disabled=move ||offer.snapshot().is_none()||io::preset_busy(&ui) on:click=move |_|{
                                            if untrack_with_diagnostics(||io::preset_busy(&ui)){return;}
                                            if !ui.appearance.with_untracked(|session|session.is_current(offer)) || ui.editor.with_untracked(Editor::stamp)!=stamp || command_palette::offer(&ui,stamp)!=offer {ui.notice.set("Appearance changed; choose it again".into());return;}
                                            let Some(snapshot)=offer.snapshot() else{return;};let mut result=Ok(());ui.presets.update(|store|result=store.add(&name.get_untracked(),snapshot));preset_result(&ui,result);
                                        }>"Add named preset in memory"</button>} }
                                    }}
                                    <ul class="appearance-presets">{move ||ui.presets.with(|store| {
                                        let version=store.version();
                                        store.records().iter().enumerate().map(|(index,record)| {
                                            let label=record.name().to_owned();let snapshot=record.snapshot();
                                            let stamp=ui.editor.with(Editor::stamp);let offer=command_palette::offer(&ui,stamp);
                                            // CLIPPY-LOCAL V075 — The view macro qualifies its generated HTML paths.
                        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for AppearancePanel (6 tags)")]
                        { view!{<li><span>{label}</span><div class="appearance-actions">
                                                <button on:click=move |_|{if ui.presets.with_untracked(|presets|presets.record(version,index).is_ok()){choose_appearance(&ui,AppearanceSource::Preset(snapshot),None);}else{ui.notice.set(PresetError::Stale.message().into());}}>"Use snapshot"</button>
                                                <button disabled=move ||io::preset_busy(&ui) on:click=move |_|{
                                                    if untrack_with_diagnostics(||io::preset_busy(&ui)){return;}
                                                    if !ui.appearance.with_untracked(|session|session.is_current(offer))||ui.editor.with_untracked(Editor::stamp)!=stamp||command_palette::offer(&ui,stamp)!=offer{ui.notice.set("Appearance changed; choose it again".into());return;}
                                                    let Some(offered)=offer.snapshot() else{ui.notice.set("Choose a usable source first".into());return;};
                                                    let mut result=Ok(());ui.presets.update(|presets|result=presets.replace(version,index,offered));preset_result(&ui,result);
                                                }>"Replace with source"</button>
                                                <button disabled=move ||io::preset_busy(&ui) on:click=move |_|{if untrack_with_diagnostics(||io::preset_busy(&ui)){return;}let mut result=Ok(());ui.presets.update(|presets|result=presets.remove(version,index));preset_result(&ui,result);}>"Delete"</button>
                                            </div></li>} }
                                        }).collect_view()
                                    })}</ul>
                                    <p role="status">{move ||ui.presets.with(|store|match store.status(){
                                        PresetStatus::Empty=>"No saved presets".into(),PresetStatus::Saved=>"Presets Saved in this browser".into(),PresetStatus::Dirty=>"Presets unsaved in memory".into(),PresetStatus::Saving=>"Saving presets\u{2026}".into(),PresetStatus::Conflict=>PresetError::Conflict.message().into(),
                                        PresetStatus::Failed(StorageFailure::Quota)=>"Preset storage full; memory presets remain usable. Export a backup.".into(),PresetStatus::Failed(_)=>"Preset storage unavailable; memory presets remain usable. Export a backup.".into(),PresetStatus::Unavailable(error)=>format!("Presets unavailable: {}. Existing storage preserved.",error.message()),
                                    })}</p>
                                    <div class="appearance-actions">{io::preset_button(&ui,false)}{io::preset_button(&ui,true)}
                                        <button disabled=move ||io::preset_busy(&ui) on:click=move |_|io::reload_presets(&ui)>"Reload stored presets"</button>
                                        {io::Download::Presets.button(&ui,"Export presets",||false,move ||io::export_presets(&ui))}</div>
                                    <p class="hint" hidden=move ||!ui.presets.with(PresetStore::requires_replacement)>"Reload or explicitly replace the stored record to resolve the conflict. Export your in-memory presets first."</p>
                                    <p class="hint">"Replacing captures and compares the current record under its lock. Reload discards only the in-memory preset list. Export first to keep it."</p>
                                    <label class="field"><span>"Import preset record into memory"</span><input type="file" accept=".json,application/json" disabled=move ||io::preset_busy(&ui) on:change=move |event|{let input=event_target::<web_sys::HtmlInputElement>(&event);if let Some(file)=input.files().and_then(|files|files.get(0)){io::import_presets(&ui,file);}input.set_value("");}/><small>"16 records maximum; complete file at most 32 KiB. Import does not write browser storage."</small></label>
                                    <p role="status" hidden=move ||!ui.preset_import_busy.get()>"Reading one bounded preset file\u{2026}"</p>
                                </details>
                            }
                    }
                }

                // CLIPPY-LOCAL V076 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for Inspector (4 tags)"
                )]
                {
                    view! {
                        <aside id="studio-widget-inspector" class="inspector panel" hidden=move ||ui.workspace.with(|workspace|workspace.active()!=Workspace::Views)>
                            <div class="panel-heading"><p class="eyebrow">"WIDGET INSPECTOR"</p><h2>{move || ui.inspected_widget().map_or("Make it yours", |(_,channel)|channel.label())}</h2></div>
                            <Show when=move || ui.inspected_widget().is_none()>
                                <div class="empty-inspector"><div class="grid-icon" aria-hidden="true">"▦"</div><h3>"Select a widget"</h3><p>"Click a tile on the display to edit its label, size, graph and warnings."</p><p>"Drag a sensor from the library into a free cell. Create an empty view for a fresh layout."</p><div class="size-samples"><span>"1 × 1"</span><span>"2 × 1"</span><span>"2 × 2"</span></div></div>
                            </Show>
                            <AppearancePanel ui/>
                            <For each=move ||{ui.inspected_widget().into_iter().collect::<Vec<_>>()} key=|key|(key.0,key.1.label()) children=move |(id,channel)|view!{<WidgetInspector ui id channel/>}/>

                        </aside>
                    }
                }
            }
        }
    }

    /// Return the Inspector view with `ui` bound to this mount.
    pub(in super::super) fn inspector(ui: &Ui) -> impl IntoView + use<> {
        view! { <Inspector ui=*ui/> }
    }
}
pub(super) use self::inspector_view::inspector;

/// Return the `WarningSettingsPanel` view with `ui` bound to this mount.
pub(super) fn warning_settings_panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V243 — WarningSettingsPanel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "WarningSettingsPanel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V244 — TypedBuilder emits an uninhabited missing-prop marker for WarningSettingsPanel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for WarningSettingsPanel"
    )]
    // CLIPPY-LOCAL V245 — Leptos rebinds the WarningSettingsPanel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the WarningSettingsPanel props while unpacking the generated builder"
    )]
    {
        /// Returns shared warning scope, paging and combined-palette fields for `ui`;
        /// milliseconds and color contrast are validated by the common editor/schema.
        #[component]
        fn WarningSettingsPanel(
            /// Shared selected/candidate objects and token-checked inspection/edit adapters.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V079 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for WarningSettingsPanel (2 tags)"
            )]
            {
                view! {
                    <div class="settings-content"><div class="settings-copy"><h3>"Give each warning its moment."</h3><p>"Messages follow priority first, then stable view and widget order. All eligible warnings cycle, including lower priorities. A new episode restarts paging; button feedback takes display priority."</p><p class="hint">"The appearance Warnings button uses synthetic data with compressed dwell. Diagnostics controls the persistent timing simulation in the shared preview dock, with Dashboard pixels, real configured dwell and completed-page acknowledgment. Neither qualifies ECU support."</p></div><div class="settings-form">
                        <Choice ui repair_invalid_draft=true label="Show warnings from" value=Signal::derive(move ||ui.editor.with(|editor|if editor.editing_config().warnings.scope==WarningScope::AllViews{"all"}else{"view"}.to_owned())) options=choices(&[("all","All views"),("view","Current view only")]) on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                            let mut settings=ui.editor.with_untracked(|editor| editor.editing_config().warnings);settings.scope=if value=="all"{WarningScope::AllViews}else{WarningScope::CurrentView};ui.typed(token,Edit::SetWarningPresentation(settings));
                        })/>
                        <Choice ui repair_invalid_draft=true label="Presentation" value=Signal::derive(move ||ui.editor.with(|editor|if editor.editing_config().warnings.mode==WarningMode::CycleOne{"one"}else{"three"}.to_owned())) options=choices(&[("one","Cycle one warning"),("three","List up to three warnings")]) on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                            let mut settings=ui.editor.with_untracked(|editor| editor.editing_config().warnings);settings.mode=if value=="one"{WarningMode::CycleOne}else{WarningMode::ListThree};ui.typed(token,Edit::SetWarningPresentation(settings));
                        })/>
                        <TextField ui field=RawField::WarningPageMilliseconds label="Page interval (ms)" hint="500\u{2013}10000; elapsed time, independent of FPS"/>
                        <h3>"Combined warning colours"</h3>
                        <p class="hint">"Used by List up to three, even with one active warning. Cycle one uses that widget's warning pair. Blink exchanges foreground and background; minimum contrast 3:1."</p>
                        <ColorField ui field=RawField::WarningColor{foreground:true} label="Combined text"/>
                        <ColorField ui field=RawField::WarningColor{foreground:false} label="Combined background"/>
                    </div></div>
                }
            }
        }

        view! { <WarningSettingsPanel ui=*ui/> }
    }
}

/// Return the `FuelSettings` view with `ui` bound to this mount.
pub(super) fn fuel_settings(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V249 — FuelSettings has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "FuelSettings has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V250 — TypedBuilder emits an uninhabited missing-prop marker for FuelSettings.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for FuelSettings"
    )]
    // CLIPPY-LOCAL V251 — Leptos rebinds the FuelSettings props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the FuelSettings props while unpacking the generated builder"
    )]
    {
        /// Returns fuel-assumption fields for `ui` with the accepted preview stoichiometry;
        /// candidate edits and the accepted ratio can differ until admission succeeds.
        #[component]
        fn FuelSettings(
            /// Shared selected/candidate objects and token-checked inspection/edit adapters.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V246 — BlendSettings has both inherent and Leptos trait builder methods.
            #[expect(
                clippy::same_name_method,
                reason = "BlendSettings has both inherent and Leptos trait builder methods"
            )]
            // CLIPPY-LOCAL V247 — TypedBuilder emits an uninhabited missing-prop marker for BlendSettings.
            #[expect(
                clippy::empty_enums,
                reason = "TypedBuilder emits an uninhabited missing-prop marker for BlendSettings"
            )]
            // CLIPPY-LOCAL V248 — Leptos rebinds the BlendSettings props while unpacking the generated builder.
            #[expect(
                clippy::shadow_reuse,
                reason = "Leptos rebinds the BlendSettings props while unpacking the generated builder"
            )]
            {
                /// Returns composition, basis, density and ratio fields for `ui`; all numeric
                /// inputs retain raw drafts and pass through shared fuel validation.
                #[component]
                fn BlendSettings(
                    /// Shared selected/candidate objects and token-checked inspection/edit adapters.
                    ui: Ui
                ) -> impl IntoView {
                    // CLIPPY-LOCAL V081 — The view macro qualifies its generated HTML paths.
                    #[expect(
                        clippy::absolute_paths,
                        reason = "Leptos emits absolute element constructors for BlendSettings (2 tags)"
                    )]
                    {
                        view! {
                            <TextField ui field=RawField::Fuel(FuelField::Percent) label="Ethanol content (%)" hint="0\u{2013}100; enter an explicit assumption or measurement"/>
                            <Choice ui repair_invalid_draft=true label="Percentage basis" value=Signal::derive(move ||if blend(&ui).basis==BlendBasis::Volume{"volume"}else{"mass"}.to_owned()) options=choices(&[("volume","Component volume"),("mass","Mass")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|edit_blend(&ui,token,|current_blend|current_blend.basis=if value=="volume"{BlendBasis::Volume}else{BlendBasis::Mass}))/>
                            <Choice ui repair_invalid_draft=true label="Composition input" value=Signal::derive(move ||if blend(&ui).composition_origin==CompositionOrigin::Assumed{"assumed"}else{"measured"}.to_owned()) options=choices(&[("assumed","Assumed"),("measured","Measured")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|edit_blend(&ui,token,|current_blend|current_blend.composition_origin=if value=="measured"{CompositionOrigin::Measured}else{CompositionOrigin::Assumed}))/>
                            <Choice ui repair_invalid_draft=true label="Density reference" value=Signal::derive(move ||if matches!(blend(&ui).density_reference,DensityReference::UnknownAssumed){"unknown"}else{"common"}.to_owned()) options=choices(&[("unknown","Unknown / assumed"),("common","Common temperature")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|edit_blend(&ui,token,|current_blend|current_blend.density_reference=if value=="common"{DensityReference::CommonCelsius(20.0)}else{DensityReference::UnknownAssumed}))/>
                            <Show when=move ||matches!(blend(&ui).density_reference,DensityReference::CommonCelsius(_))><TextField ui field=RawField::Fuel(FuelField::ReferenceCelsius) label="Reference temperature (\u{b0}C)" hint="\u{2212}30 to 60; both component densities at this temperature"/></Show>
                            <div class="field-pair"><TextField ui field=RawField::Fuel(FuelField::GasolineRatio) label="Gasoline ratio" hint="5\u{2013}25"/><TextField ui field=RawField::Fuel(FuelField::EthanolRatio) label="Ethanol ratio" hint="5\u{2013}25; below gasoline"/></div>
                            <div class="field-pair"><TextField ui field=RawField::Fuel(FuelField::GasolineDensity) label="Gasoline kg/L" hint="0.5\u{2013}1.2"/><TextField ui field=RawField::Fuel(FuelField::EthanolDensity) label="Ethanol kg/L" hint="0.5\u{2013}1.2"/></div>
                        }
                    }
                }

                // CLIPPY-LOCAL V080 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for FuelSettings (5 tags)"
                )]
                {
                    view! {
                        <div class="settings-content"><div class="settings-copy"><h3>"Lambda, in your fuel's language."</h3><p>"AFR = lambda × stoichiometric ratio. E5 means up to 5% ethanol, not a measured tank composition."</p><p>"An ethanol blend remains an estimate. Declare the inputs and their basis; the Pico resolves the ratio once at boot."</p><div class="ratio-readout"><small>"RESOLVED STOICHIOMETRY"</small><b>{move || ui.editor.with(|editor|format!("{:.4} : 1",editor.preview().stoich()))}</b></div></div><div class="settings-form">
                            <Choice ui repair_invalid_draft=true label="AFR scale" value=Signal::derive(move ||ui.editor.with(|editor|match editor.editing_config().fuel{Fuel::EquivalentGasoline=>"eq",Fuel::Stoichiometric{ratio: _}=>"ratio",Fuel::MassBlend { origin: _, inputs: _ } | Fuel::VolumeBlend { origin: _, inputs: _ }=>"blend"}.to_owned())) options=choices(&[("eq","Gasoline-equivalent 14.7"),("ratio","Explicit stoichiometric ratio"),("blend","Ethanol blend estimate")]) on_change=Callback::new(move |(token,value):(FieldToken,String)|ui.typed(token,Edit::SetFuel(match value.as_str(){"ratio"=>Fuel::Stoichiometric{ratio:14.7},"blend"=>Fuel::ethanol_blend(Blend::illustrative()),_=>Fuel::EquivalentGasoline})))/>
                            <Show when=move ||ui.editor.with(|editor|matches!(editor.editing_config().fuel,Fuel::Stoichiometric{ratio: _}))><TextField ui field=RawField::Fuel(FuelField::Ratio) label="Stoichiometric ratio" hint="5\u{2013}25"/></Show>
                            <Show when=move ||ui.editor.with(|editor|matches!(editor.editing_config().fuel,Fuel::MassBlend { origin: _, inputs: _ } | Fuel::VolumeBlend { origin: _, inputs: _ }))><BlendSettings ui/></Show>
                        </div></div>
                    }
                }
            }
        }

        view! { <FuelSettings ui=*ui/> }
    }
}

/// Private `SourceSettings` builder and its mount call.
// CLIPPY-LOCAL V255 — SourceSettings has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "SourceSettings has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V256 — TypedBuilder emits an uninhabited missing-prop marker for SourceSettings.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for SourceSettings"
)]
// CLIPPY-LOCAL V257 — Leptos rebinds the SourceSettings props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the SourceSettings props while unpacking the generated builder"
)]
mod source_settings_view {
    use super::*;
    /// Returns channel-shared source settings for `ui`; pending JSON disables channel
    /// selection and changing channel remounts its source controls.
    #[component]
    fn SourceSettings(
        /// Shared selected/candidate objects and token-checked inspection/edit adapters.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V252 — SourcePanel has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "SourcePanel has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V253 — TypedBuilder emits an uninhabited missing-prop marker for SourcePanel.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for SourcePanel"
        )]
        // CLIPPY-LOCAL V254 — Leptos rebinds the SourcePanel props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the SourcePanel props while unpacking the generated builder"
        )]
        {
            /// Returns catalogue, route and timing fields for `channel` in `ui`. Selecting a
            /// definition resets its source defaults; displayed example CAN IDs do not discover
            /// an ECU, qualify a source, or initiate traffic.
            #[component]
            fn SourcePanel(
                /// Shared selected/candidate objects and token-checked inspection/edit adapters.
                ui: Ui,
                /// Canonical measurement channel whose configured source and route are inspected.
                channel: Channel,
            ) -> impl IntoView {
                let source = move || {
                    ui.editor.with(|editor| {
                        *super::super::simulation::channel_slot(channel, editor.editing_config().sources.each_ref())
                    })
                };
                let options = DEFINITIONS
                    .into_iter()
                    .filter(|id| {
                        definition(*id)
                            .channel
                            .is_none_or(|selected_channel| selected_channel == channel)
                    })
                    .map(|id| (format!("{id:?}"), definition(id).name.to_owned()))
                    .collect::<Vec<_>>();
                // CLIPPY-LOCAL V084 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for SourcePanel (10 tags)"
                )]
                {
                    view! {
                            <div class="source-panel">
                                <Choice ui repair_invalid_draft=true label="Source definition" value=Signal::derive(move ||format!("{:?}",source().definition)) options on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                                    if let Some(id)=DEFINITIONS.into_iter().find(|id|format!("{id:?}")==value){ui.typed(token,Edit::SetSource{channel,source:definition(id).source(channel)});}
                                })/>
                                <div class="source-evidence"><span class="chip">{move ||format!("{:?}",source().evidence)}</span><code>{move ||format!("{:?}",source().access)}</code><p>{move ||definition(source().definition).interpretation}</p>
                                    <p class="hint">{move ||match definition(source().definition).unavailable{Some(reason)=>format!("Unavailable in vehicle mode: {reason:?}"),None if source().definition==DefinitionId::Disabled=>"Channel disabled".into(),None=>"Implemented generic decoder. Deployment qualification and ECU capability are still required.".into()}}</p>
                                    <button on:click=move |_|{ui.reference.update(|state|state.open_definition(source().definition));workspaces::activate(&ui,Workspace::EcuReference);}>"Why this source? Open ECU Reference"</button>
                                    <div class="source-links">{move ||definition(source().definition).references().iter().enumerate().map(|(index,url)|{
                    // CLIPPY-LOCAL V085 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for SourcePanel (1 tag)")]
                    { view!{<a href=*url target="_blank" rel="noopener noreferrer">{format!("Reference {} ↗",index.saturating_add(1))}</a>} }
                    }).collect_view()}</div>
                                </div>
                                <Choice ui repair_invalid_draft=true label="Route" value=Signal::derive(move ||match source().route{Route::DeploymentProfile=>"profile",Route::Unknown=>"unknown",Route::Physical11{request: _, response: _}=>"physical"}.to_owned()) options=choices(&[("profile","Deployment profile"),("unknown","Unknown"),("physical","Explicit physical 11-bit pair")]) on_change=Callback::new(move |(token,value):(FieldToken,String)| {
                                    let mut updated=source();updated.route=match value.as_str(){"profile"=>Route::DeploymentProfile,"physical"=>Route::Physical11{request:0x7e0,response:0x7e8},_=>Route::Unknown};ui.typed(token,Edit::SetSource{channel,source:updated});
                                })/>
                                <Show when=move ||matches!(source().route,Route::Physical11{request: _, response: _})><p class="hint">"Explicit IDs must match the reviewed deployment pair. Defaults shown here are examples, not a discovered ECU."</p><div class="field-pair"><TextField ui field=RawField::Source(channel,SourceField::Request) label="Request ID" hint="0x000\u{2013}0x7FF physical route"/><TextField ui field=RawField::Source(channel,SourceField::Response) label="Response ID" hint="11-bit; distinct from request"/></div></Show>
                                <Toggle ui repair_invalid_draft=true label="Polling requested" value=Signal::derive(move ||matches!(source().poll,Poll::EveryMs(_))) on_change=Callback::new(move |(token,value)| {let mut updated=source();updated.poll=if value{Poll::EveryMs(minimum_period(channel))}else{Poll::Off};ui.typed(token,Edit::SetSource{channel,source:updated});})/>
                                <Show when=move ||matches!(source().poll,Poll::EveryMs(_))><TextField ui field=RawField::Source(channel,SourceField::PollMilliseconds) label="Poll period (ms)" hint="Channel floor applies; maximum 10000"/></Show>
                                <TextField ui field=RawField::Source(channel,SourceField::FreshnessMilliseconds) label="Freshness limit (ms)" hint="May tighten the channel cap; cannot extend it"/>
                            </div>
                        }
                }
            }

            let selected = ui.source_channel;
            // CLIPPY-LOCAL V082 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for SourceSettings (5 tags)"
            )]
            {
                view! {
                        <div class="settings-content"><div class="settings-copy"><h3>"Know where a value comes from."</h3><p>"Each channel shares one source across all views. Catalogue entries retain request, decoder and documentary evidence."</p><p class="hint">"DNUC / Simos candidates are unverified on your ECU. A configuration cannot qualify a transport or enable an unimplemented decoder."</p>
                            <label class="field"><span>"Channel"</span><select disabled=move ||ui.editor.with(Editor::has_pending_json) prop:value=move ||selected.get().index().to_string() on:change=move |event|{if let Ok(index)=event_target_value(&event).parse::<usize>() && let Some(channel)=Channel::ALL.get(index){selected.set(*channel);}}>
                                {Channel::ALL.into_iter().map(|channel|{
                // CLIPPY-LOCAL V083 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for SourceSettings (1 tag)")]
                { view!{<option value=channel.index().to_string()>{channel.label()}</option>} }
                }).collect_view()}
                            </select></label>
                        </div><div class="settings-form"><For each=move ||vec![selected.get()] key=|channel|channel.index() children=move |channel|view!{<SourcePanel ui channel/>}/></div></div>
                    }
            }
        }
    }

    /// Return the `SourceSettings` view with `ui` bound to this mount.
    pub(in super::super) fn source_settings(ui: &Ui) -> impl IntoView + use<> {
        view! { <SourceSettings ui=*ui/> }
    }
}
pub(super) use self::source_settings_view::source_settings;
