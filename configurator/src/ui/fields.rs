//! Browser field bindings, retained raw repairs and revision-aware accepted-edit feedback.
use dashboard_config_tools::project::ProjectError;
use dashboard_configurator::ble::format_address;
use dashboard_configurator::event_adapters::FieldCommit;

use super::{
    AriaAttributes as _,
    BleField,
    Callable as _,
    Category,
    ChoiceProps,
    ClassAttribute as _,
    CollectView as _,
    Color,
    ColorFieldProps,
    ConfigError,
    DensityReference,
    Editor,
    EditorError,
    Effect,
    ElementChild as _,
    ErrorCode,
    Field,
    FieldToken,
    Fuel,
    FuelField,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    GraphRange,
    InspectionOwner,
    InspectionTarget,
    IntoView,
    LedField,
    Notice,
    OnAttribute as _,
    Poll,
    PropAttribute as _,
    RawField,
    Registry,
    Route,
    RwSignal,
    Set as _,
    SetValue as _,
    Signal,
    SourceField,
    StoredValue,
    TargetOwner,
    TextField,
    TextFieldProps,
    ToggleProps,
    Ui,
    UpdateValue as _,
    ValidationError,
    Widget,
    WidgetField,
    With as _,
    WithUntracked as _,
    command_palette,
    component,
    event_target,
    event_target_checked,
    event_target_value,
    json_editor,
    on_cleanup,
    view,
    workspaces,
};

/// Finalizes `commit` against `ui` and emits one accepted-revision event with `label`;
/// disposed signals or no accepted change produce no event or simulator restart.
fn finish_field(
    ui: &Ui,
    commit: StoredValue<FieldCommit>,
    label: &'static str,
) {
    let revision =
        commit.try_update_value(|pending| ui.editor.try_with_untracked(|editor| pending.finish(editor)).flatten());
    if let Some(Some(committed_revision)) = revision {
        ui.event(&Notice::info(
            Category::Editor,
            "editor.accepted",
            Some(label),
            format!("Accepted configuration revision {}", committed_revision.get()),
        ));
        if !ui.editor.with_untracked(|editor| ui.dock.synchronize(ui, editor)) {
            return;
        }
        ui.dock.report_restart(ui);
    }
}

/// Returns a legacy ASCII control ID from `field`'s debug spelling; non-alphanumerics
/// become hyphens. Registry bindings provide candidate-position IDs where available.
pub(super) fn field_id(field: RawField) -> String {
    format!("field-{field:?}")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Returns the representative raw control for `error`, or `None` for unsupported
/// semantic fields or missing widget/view IDs; range errors focus the first boundary.
fn validation_raw(error: ValidationError) -> Option<RawField> {
    let field = match error.field {
        Field::BlePeer => return Some(RawField::Ble(BleField::Address)),
        Field::BleConnectTimeout => return Some(RawField::Ble(BleField::ConnectTimeout)),
        Field::BleResponseTimeout => return Some(RawField::Ble(BleField::ResponseTimeout)),
        Field::BlePollGap => return Some(RawField::Ble(BleField::PollGap)),
        Field::HistorySeconds(channel) => return Some(RawField::HistorySeconds(channel)),
        Field::LedBrightness(warning) => {
            return Some(RawField::Led {
                warning,
                field: LedField::Brightness,
            });
        }
        Field::LedPeriod(warning) => {
            return Some(RawField::Led {
                warning,
                field: LedField::Period,
            });
        }
        Field::LedOnPercent(warning) => {
            return Some(RawField::Led {
                warning,
                field: LedField::OnPercent,
            });
        }
        Field::WarningPage => return Some(RawField::WarningPageMilliseconds),
        Field::WarningColors => return Some(RawField::WarningColor { foreground: true }),
        Field::ViewName => return Some(RawField::ViewName(error.view?)),
        Field::FuelRatio => return Some(RawField::Fuel(FuelField::Ratio)),
        Field::FuelPercent => return Some(RawField::Fuel(FuelField::Percent)),
        Field::FuelGasolineRatio => return Some(RawField::Fuel(FuelField::GasolineRatio)),
        Field::FuelEthanolRatio => return Some(RawField::Fuel(FuelField::EthanolRatio)),
        Field::FuelGasolineDensity => return Some(RawField::Fuel(FuelField::GasolineDensity)),
        Field::FuelEthanolDensity => return Some(RawField::Fuel(FuelField::EthanolDensity)),
        Field::FuelReference => return Some(RawField::Fuel(FuelField::ReferenceCelsius)),
        Field::Smoothing => WidgetField::SmoothingMilliseconds,
        Field::PeakHold => WidgetField::PeakHoldMilliseconds,
        Field::Reference => WidgetField::Reference,
        Field::BandMinimum(index) | Field::BandOrder(index) => WidgetField::BandMinimum(index),
        Field::BandMaximum(index) => WidgetField::BandMaximum(index),
        Field::BandLabel(index) => WidgetField::BandLabel(index),
        Field::BandColor(index) => WidgetField::BandColor(index),
        Field::WarningTriggerHigh => WidgetField::WarningTriggerHigh,
        Field::WarningClearHigh => WidgetField::WarningClearHigh,
        Field::WarningSnooze => WidgetField::WarningSnoozeSeconds,
        Field::WarningTrigger => WidgetField::WarningTrigger,
        Field::WarningClear => WidgetField::WarningClear,
        Field::WarningOn => WidgetField::WarningOn,
        Field::WarningOff => WidgetField::WarningOff,
        Field::WarningMessage => WidgetField::WarningMessage,
        Field::WarningLoad => WidgetField::WarningLoad,
        Field::GraphRange => WidgetField::GraphMinimum,
        Field::Color(role) => WidgetField::Color(role),
        Field::GaugeRange => WidgetField::GaugeMinimum,
        Field::Label => WidgetField::Label,
        Field::Decimals => WidgetField::Decimals,
        Field::IgnitionWarningPresentation
        | Field::WarningApplicability
        | Field::Graph
        | Field::Average
        | Field::Extrema
        | Field::Trend
        | Field::GaugeKind
        | Field::WarningEnabled
        | Field::PeakMode
        | Field::ReferenceMode
        | Field::Controls(_)
        | Field::Version
        | Field::CatalogueVersion
        | Field::Views
        | Field::ViewId
        | Field::BootView
        | Field::WidgetId
        | Field::WidgetView
        | Field::Placement
        | Field::Afr
        | Field::Readout
        | Field::Secondary
        | Field::BandCount
        | Field::WarningAcknowledge
        | Field::WarningMode
        | Field::SourceDefinition
        | Field::SourceAccess
        | Field::SourceDecoder
        | Field::SourceEvidence
        | Field::SourceRoute
        | Field::SourcePoll
        | Field::SourceFreshness => return None,
    };
    Some(RawField::Widget(error.widget?, field))
}

/// Captured reducer authority for one browser input callback, rechecked on dispatch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RawBinding {
    /// Ordinary field edit within the captured editor revision.
    Normal(
        /// Revision/selection-aware field capability.
        FieldToken,
    ),
    /// New raw input scoped to a current inspected object.
    Located(
        /// Object inspection proof with unambiguous stable ID.
        InspectionTarget,
    ),
    /// Repair of an already retained raw row.
    Retained(
        /// Exact raw-row inspection authority.
        InspectionTarget,
    ),
}
/// Returns suitable authority for `field` in `editor` and `ui`'s current inspection.
///
/// Pending JSON, stale/ambiguous inspection or unsupported located repairs return `None`. Fields outside the
/// inspected owner use the ordinary reducer token.
fn raw_binding(
    ui: &Ui,
    editor: &Editor,
    field: RawField,
) -> Option<RawBinding> {
    if editor.has_pending_json() {
        return None;
    }
    if let Some(target) = ui.inspection.get() {
        let resolved = Registry::resolve(editor, target).ok()?;
        if !resolved.inspection.id_lookup_unambiguous {
            return None;
        }
        let owner = Registry::raw_owner(editor, field)?;
        let same = owner == target.owner()
            || matches!(
                (owner, target.owner()),
                (TargetOwner::Widget(source) | TargetOwner::Band(source, _), TargetOwner::Band(destination, _))
                | (TargetOwner::Band(source, _), TargetOwner::Widget(destination))
                if source == destination
            );
        if same {
            if let Some(index) = editor.raw_fields().iter().position(|raw| raw.field == field) {
                return editor.raw_inspection_target(index).ok().map(RawBinding::Retained);
            }
            if resolved.inspection.field.is_none()
                && resolved.inspection.raw_field.is_none()
                && editor.action_readiness().block.is_none()
            {
                return editor
                    .object_inspection_target(match owner {
                        TargetOwner::Widget(index) | TargetOwner::Band(index, _) => InspectionOwner::Widget { index },
                        TargetOwner::View(index) => InspectionOwner::View { index },
                        TargetOwner::Channel(channel) => InspectionOwner::Channel(channel),
                        TargetOwner::Root | TargetOwner::Led(_) | TargetOwner::Button(..) | TargetOwner::Encoder(_) => {
                            InspectionOwner::Root
                        }
                    })
                    .ok()
                    .map(RawBinding::Located);
            }
            return None;
        }
    }
    Some(RawBinding::Normal(editor.field_token()))
}
/// Applies `text` for `field` through captured `binding` in `ui`; returns the quiet reducer outcome and
/// refreshes inspection only on success.
///
/// Reducers reject stale tokens and may retain invalid raw values without replacing the accepted
/// configuration.
fn dispatch_raw(
    ui: &Ui,
    binding: RawBinding,
    field: RawField,
    text: String,
) -> bool {
    let inspection = ui.inspection.get_untracked();
    let ok = ui.run_quiet(move |editor| {
        match binding {
            RawBinding::Normal(token) => editor.set_raw(token, field, text),
            RawBinding::Located(target) => editor.set_located_raw(target, field, text),
            RawBinding::Retained(target) => editor.set_inspected_raw(target, text),
        }
    });
    if ok && let Some(target) = inspection {
        ui.refresh_inspection(target);
    }
    ok
}

/// Applies preset `text` to `field` in `ui` only if captured `token` is current and
/// a suitable raw binding exists; otherwise shows a stale/unavailable notice.
pub(super) fn preset_raw(
    ui: &Ui,
    token: FieldToken,
    field: RawField,
    text: String,
) {
    let binding = ui.editor.with_untracked(|editor| {
        if token == editor.field_token() {
            raw_binding(ui, editor, field)
        } else {
            None
        }
    });
    if let Some(current_binding) = binding {
        ui.confirm_feedback(dispatch_raw(ui, current_binding, field, text));
    } else {
        ui.notice.set("That field callback is stale or unavailable.".into());
    }
}

/// Return the formatted `field` from the candidate `widget` in canonical units, with RGB colours
/// in hex and empty text for absent bands or automatic graph limits.
fn widget_value(
    widget: &Widget,
    field: WidgetField,
) -> String {
    let band = |index: u8| widget.advanced.bands().get(usize::from(index));
    match field {
        WidgetField::SmoothingMilliseconds => widget.advanced.smoothing_ms.to_string(),
        WidgetField::PeakHoldMilliseconds => widget.advanced.peak_hold_ms.to_string(),
        WidgetField::Reference => widget.advanced.reference.to_string(),
        WidgetField::WarningTriggerHigh => widget.warning.advanced.trigger_high.to_string(),
        WidgetField::WarningClearHigh => widget.warning.advanced.clear_high.to_string(),
        WidgetField::WarningSnoozeSeconds => widget.warning.advanced.snooze_s.to_string(),
        WidgetField::BandMinimum(index) => band(index).map_or_default(|item| item.min.to_string()),
        WidgetField::BandMaximum(index) => band(index).map_or_default(|item| item.max.to_string()),
        WidgetField::BandColor(index) => band(index).map_or_default(|item| item.color.hex().to_string()),
        WidgetField::BandLabel(index) => band(index).map_or_default(|item| item.label().to_owned()),
        WidgetField::Label => widget.label.to_string(),
        WidgetField::Color(role) => role.get(&widget.colors).hex().to_string(),
        WidgetField::Decimals => widget.display.decimals.to_string(),
        WidgetField::GaugeMinimum => widget.gauge.min.to_string(),
        WidgetField::GaugeMaximum => widget.gauge.max.to_string(),
        WidgetField::GraphMinimum => {
            match widget.display.graph_range {
                GraphRange::Fixed { min, max: _ } => min.to_string(),
                GraphRange::Auto => String::new(),
            }
        }
        WidgetField::GraphMaximum => {
            match widget.display.graph_range {
                GraphRange::Fixed { max, min: _ } => max.to_string(),
                GraphRange::Auto => String::new(),
            }
        }
        WidgetField::WarningMessage => widget.warning.message.to_string(),
        WidgetField::WarningTrigger => widget.warning.trigger.to_string(),
        WidgetField::WarningClear => widget.warning.clear.to_string(),
        WidgetField::WarningLoad => widget.warning.min_load_percent.to_string(),
        WidgetField::WarningOn => widget.warning.on_ms.to_string(),
        WidgetField::WarningOff => widget.warning.off_ms.to_string(),
    }
}

/// Return the formatted `field` from the candidate `fuel` model. Unspecified density references and inactive values
/// remain empty.
fn fuel_value(
    fuel: Fuel,
    field: FuelField,
) -> String {
    match fuel {
        Fuel::Stoichiometric { ratio } => ratio.to_string(),
        Fuel::MassBlend {
            inputs: blend,
            origin: _,
        }
        | Fuel::VolumeBlend {
            inputs: blend,
            origin: _,
        } => {
            match field {
                FuelField::Percent => blend.percent.to_string(),
                FuelField::GasolineRatio => blend.gasoline_stoich.to_string(),
                FuelField::EthanolRatio => blend.ethanol_stoich.to_string(),
                FuelField::GasolineDensity => blend.gasoline_density.to_string(),
                FuelField::EthanolDensity => blend.ethanol_density.to_string(),
                FuelField::ReferenceCelsius => {
                    match blend.density_reference {
                        DensityReference::CommonCelsius(degrees) => degrees.to_string(),
                        DensityReference::UnknownAssumed => String::new(),
                    }
                }
                FuelField::Ratio => String::new(),
            }
        }
        Fuel::EquivalentGasoline => String::new(),
    }
}

/// Returns retained text for `field` in `editor` before formatting candidate values.
///
/// Absent objects/bands and inactive optional values produce an empty string; numbers retain schema units,
/// colours use RGB hex and physical CAN IDs use hexadecimal.
pub(super) fn raw_value(
    editor: &Editor,
    field: RawField,
) -> String {
    if let Some(raw) = editor.raw_fields().iter().find(|raw| raw.field == field) {
        return raw.text.clone();
    }
    Registry::with_candidate(editor, |candidate| {
        match field {
            RawField::Ble(ble_field) => {
                match ble_field {
                    BleField::Address => format_address(candidate.ble.peer.address),
                    BleField::ConnectTimeout => candidate.ble.connect_timeout_ms.to_string(),
                    BleField::ResponseTimeout => candidate.ble.response_timeout_ms.to_string(),
                    BleField::PollGap => candidate.ble.poll_gap_ms.to_string(),
                }
            }
            RawField::HistorySeconds(channel) => {
                candidate
                    .history_seconds
                    .get(channel.index())
                    .map_or_default(ToString::to_string)
            }
            RawField::Led {
                warning,
                field: led_field,
            } => {
                let pattern = if warning {
                    candidate.led.warning
                } else {
                    candidate.led.normal
                };
                match led_field {
                    LedField::Color => pattern.color.hex().to_string(),
                    LedField::Brightness => pattern.brightness_percent.to_string(),
                    LedField::Period => pattern.period_ms.to_string(),
                    LedField::OnPercent => pattern.on_percent.to_string(),
                }
            }
            RawField::ControlHoldMilliseconds => candidate.controls.hold_ms.to_string(),
            RawField::ViewName(id) => {
                candidate
                    .views
                    .iter()
                    .find(|view| view.id == id)
                    .map_or_default(|view| view.name.to_string())
            }
            RawField::Widget(id, target) => {
                candidate
                    .widgets
                    .iter()
                    .find(|widget| widget.id == id)
                    .map_or_default(|widget| widget_value(widget, target))
            }
            RawField::WarningPageMilliseconds => candidate.warnings.page_ms.to_string(),
            RawField::WarningColor { foreground } => {
                if foreground {
                    candidate.warning_colors.foreground
                } else {
                    candidate.warning_colors.background
                }
                .hex()
                .to_string()
            }
            RawField::Fuel(target) => fuel_value(candidate.fuel, target),
            RawField::Source(channel, source_field) => {
                let Some(source) = candidate.sources.get(channel.index()) else {
                    return String::new();
                };
                match source_field {
                    SourceField::Request => {
                        match source.route {
                            Route::Physical11 { request, response: _ } => format!("0x{request:03X}"),
                            Route::Unknown | Route::DeploymentProfile => String::new(),
                        }
                    }
                    SourceField::Response => {
                        match source.route {
                            Route::Physical11 { response, request: _ } => format!("0x{response:03X}"),
                            Route::Unknown | Route::DeploymentProfile => String::new(),
                        }
                    }
                    SourceField::PollMilliseconds => {
                        match source.poll {
                            Poll::EveryMs(interval) => interval.to_string(),
                            Poll::Off => String::new(),
                        }
                    }
                    SourceField::FreshnessMilliseconds => source.freshness_ms.to_string(),
                }
            }
        }
    })
}

/// Resolve the warning timing fields in `props` for both popup and independent use.
///
/// The panel supplies a popup-specific lock. Synchronized Blink still uses
/// independent timing during startup and background warnings. JSON, inspection
/// and revision checks remain separate in `raw_binding`.
fn timing_controls(props: &mut TextFieldProps) {
    let RawField::Led { warning: true, field } = props.field else {
        return;
    };
    let active = match field {
        LedField::Period => {
            props.hint = "200\u{2013}10000 ms for Breathe and independent Blink.".into();
            super::LedPatternKind::uses_period
        }
        LedField::OnPercent => {
            props.hint = "10\u{2013}90% of each independent Blink cycle. Also applies when the popup is hidden.".into();
            super::LedPatternKind::uses_on_percent
        }
        LedField::Color | LedField::Brightness => return,
    };
    let ui = props.ui;
    let popup_lock = props.disabled;
    props.disabled = Some(Signal::derive(move || {
        popup_lock.is_some_and(|lock| lock.get())
            && ui.editor.with(|editor| {
                let settings = &editor.editing_config().led;
                !settings.sync_warning_blink || !active(settings.warning.kind)
            })
    }));
}

/// Return the `TextField` view for the captured `props` and their owner-bound callbacks.
pub(super) fn text_field(props: TextFieldProps) -> impl IntoView {
    let mut resolved = props;
    timing_controls(&mut resolved);
    let TextFieldProps {
        ui,
        field,
        label,
        hint,
        id,
        accessible_label,
        disabled,
    } = resolved;
    let dom_id = move || if id.is_empty() { ui.raw_dom(field) } else { id.clone() };
    let text = RwSignal::new(ui.editor.with_untracked(|editor| raw_value(editor, field)));
    let focused = RwSignal::new(false);
    let focus_key = StoredValue::new(ui.editor.with_untracked(FieldCommit::begin));
    let binding = RwSignal::new(ui.editor.with_untracked(|editor| raw_binding(&ui, editor, field)));
    let effect = Effect::new(move |_| {
        ui.editor.with(|editor| {
            let current = raw_binding(&ui, editor, field);
            // Keep a local numeric prefix ("0.") only for this field's own
            // acknowledged input. Import/undo/external revisions replace it,
            // even when focus never left this input.
            if !focused.get_untracked() || binding.get_untracked() != current {
                text.set(raw_value(editor, field));
            }
            binding.set(current);
        });
    });
    on_cleanup(move || effect.stop());
    // CLIPPY-LOCAL V038 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for text_field (5 tags)"
    )]
    {
        view! {
            <label class="field">
                <span>{label}</span>
                <input id=dom_id aria-label=accessible_label disabled=move ||disabled.is_some_and(|current_disabled|current_disabled.get()) ||binding.get().is_none() type="text" maxlength="1024" autocomplete="off" spellcheck="false"
                    prop:value=move || text.get()
                    aria-invalid=move || ui.editor.with(|editor| editor.raw_fields().iter().any(|raw| raw.field == field)).to_string()
                    on:focus=move |_| {focused.set(true); focus_key.set_value(ui.editor.with_untracked(FieldCommit::begin));}
                    on:blur=move |_| { focused.set(false); text.set(ui.editor.with_untracked(|editor| raw_value(editor, field))); finish_field(&ui,focus_key,label); }
                    on:input=move |event| {
                        let Some(Some(token)) = binding.try_get_untracked() else { return; };
                        let value = event_target_value(&event);
                        text.set(value.clone());
                        let before=ui.editor.with_untracked(Editor::accepted_config_key);
                        let result = dispatch_raw(&ui,token,field,value);
                        focus_key.update_value(|commit|ui.editor.with_untracked(|editor|commit.observe(before,editor)));
                        if result { binding.set(ui.editor.with_untracked(|editor|raw_binding(&ui,editor,field))); }
                        else { text.set(ui.editor.with_untracked(|editor| raw_value(editor, field))); }
                    } />
                <small>{hint}</small>
                <small class="control-error">{move || ui.editor.with(|editor| editor.draft_error().filter(|error| {
                    *error == EditorError::Parse(field) || matches!(*error, EditorError::Validation(issue) if validation_raw(issue)==Some(field))
                }).map(error_text))}</small>
            </label>
        }
    }
}

/// Return the Choice view for the captured `props` and their owner-bound callbacks.
pub(super) fn choice(props: ChoiceProps) -> impl IntoView {
    let ChoiceProps {
        ui,
        label,
        value,
        options,
        on_change,
        layout,
        repair_invalid_draft,
        id,
        dynamic_id,
        accessible_label,
        disabled,
        disabled_values,
    } = props;
    let dom_id = move || {
        dynamic_id.map_or_else(
            || {
                if id.is_empty() {
                    ui.control_id(label)
                } else {
                    id.clone()
                }
            },
            |label_id| label_id.get(),
        )
    };
    let binding = RwSignal::new(ui.editor.with_untracked(Editor::field_token));
    let effect = Effect::new(move |_| binding.set(ui.editor.with(Editor::field_token)));
    on_cleanup(move || effect.stop());
    let known_values = options.iter().map(|entry| entry.0.clone()).collect::<Vec<_>>();
    // CLIPPY-LOCAL V039 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for choice (4 tags)"
    )]
    {
        view! {
                <label class="field"><span>{label}</span>
                    <select id=dom_id title=move ||ui.control_reason(label) aria-label=accessible_label prop:value=move || value.get() disabled=move || ui.inspect_read_only() || disabled.is_some_and(|current_disabled| current_disabled.get()) || if repair_invalid_draft { false } else if layout { ui.layout_locked() } else { ui.invalid() }
                        on:change=move |event| {
                            let before=ui.editor.with_untracked(Editor::accepted_config_key);
                            if let Some(token) = binding.try_get_untracked() { on_change.run((token,event_target_value(&event))); }
                            ui.accepted_field(before,label);
                            event_target::<web_sys::HtmlSelectElement>(&event).set_value(&value.get_untracked());
                        }>
                        {options.into_iter().map(|(option_value,option_label)| {let check=option_value.clone();{
        // CLIPPY-LOCAL V040 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for choice (1 tag)")]
        { view! { <option value=option_value disabled=move ||disabled_values.is_some_and(|diagnostic|diagnostic.get().contains(&check))>{option_label}</option> } }
        }}).collect_view()}
                        {move || { let current=value.get(); (!known_values.contains(&current)).then(||{
        // CLIPPY-LOCAL V041 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for choice (1 tag)")]
        { view!{<option value=current.clone() disabled=true>{format!("{current} (unsupported stored value)")}</option>} }
        }) }}
                    </select>
                    <small class="hint">{move ||ui.control_reason(label)}</small>
                </label>
            }
    }
}

/// Return the Toggle view for the captured `props` and their owner-bound callbacks.
pub(super) fn toggle(props: ToggleProps) -> impl IntoView {
    let ToggleProps {
        ui,
        label,
        value,
        on_change,
        repair_invalid_draft,
        id,
        disabled,
    } = props;
    let dom_id = move || {
        if id.is_empty() {
            ui.control_id(label)
        } else {
            id.clone()
        }
    };
    let binding = RwSignal::new(ui.editor.with_untracked(Editor::field_token));
    let effect = Effect::new(move |_| binding.set(ui.editor.with(Editor::field_token)));
    on_cleanup(move || effect.stop());
    // CLIPPY-LOCAL V042 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for toggle (3 tags)"
    )]
    {
        view! {
            <label class="toggle"><span>{label}</span><input id=dom_id type="checkbox"
                prop:checked=move || value.get() disabled=move || ui.inspect_read_only() || disabled.is_some_and(|current_disabled|current_disabled.get()) || (!repair_invalid_draft && ui.invalid())
                on:change=move |event| {
                    let before=ui.editor.with_untracked(Editor::accepted_config_key);
                    if let Some(token) = binding.try_get_untracked() { on_change.run((token,event_target_checked(&event))); }
                    ui.accepted_field(before,label);
                    event_target::<web_sys::HtmlInputElement>(&event).set_checked(value.get_untracked());
                } /><i aria-hidden="true"></i></label>
        }
    }
}

/// Returns owned value/label pairs copied from `items`, preserving order and duplicates.
pub(super) fn choices(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|&(value, label)| (value.to_owned(), label.to_owned()))
        .collect()
}

/// Return a field-specific repair hint for `error` without logging input values.
fn validation_text(error: ValidationError) -> String {
    let reason = match error.code {
        _ if error.field == Field::BlePeer => {
            "Enter the explicit adapter address. Zero is allowed only with BLE disabled; broadcast and private \
             rotating addresses are unsupported. Random static addresses require top bits 11 and a nontrivial random \
             part."
        }
        ErrorCode::Contrast => {
            "Colours need at least 3:1 contrast after RGB565 conversion. Repair the palette or discard the edit."
        }
        ErrorCode::Overlap if matches!(error.field, Field::BandOrder(_)) => {
            "Bands must be ordered without overlap. Touching endpoints are allowed."
        }
        ErrorCode::Overlap => "Widgets overlap. Choose free cells or a smaller size.",
        ErrorCode::Text if matches!(error.field, Field::BandLabel(_)) => {
            "Use 0\u{2013}5 printable ASCII characters. Empty is allowed; a nonempty label cannot be only spaces. The \
             invalid preview keeps the last bounded label; exact typed text stays here."
        }
        ErrorCode::Text => "Use nonempty printable ASCII within the shown character limit.",
        ErrorCode::Hysteresis => {
            "High: clear < trigger; low: trigger < clear. Outside window: trigger low < clear low \u{2264} clear high \
             < trigger high. Inside window: clear low < trigger low \u{2264} trigger high < clear high."
        }
        ErrorCode::Bounds => "The value is outside the allowed range.",
        ErrorCode::Incompatible => "This option does not apply to this channel.",
        ErrorCode::FuelBasis => "Measured volume blends need a common density reference temperature.",
        ErrorCode::SourceMetadata => "Source metadata must match the selected catalogue definition.",
        _ if error.field == Field::WarningAcknowledge => {
            "Bind a Dashboard onboard button to Acknowledge warnings in Device controls before enabling latch or \
             snooze."
        }
        ErrorCode::Empty | ErrorCode::Version | ErrorCode::Reference | ErrorCode::Duplicate => {
            "The configuration has an invalid or missing reference."
        }
    };
    let field = if let Field::Color(role) = error.field {
        role.label().to_owned()
    } else if error.field == Field::WarningColors {
        "Combined warning colours".to_owned()
    } else if error.field == Field::GaugeRange {
        "Gauge limits (finite, at least 0.001 apart)".to_owned()
    } else {
        format!("{:?}", error.field)
            .replace("Warning", "Warning ")
            .replace("Fuel", "Fuel ")
    };
    format!("{field}: {reason}")
}

/// Returns concise repair guidance for `error`, retaining debug classification for
/// unsupported cases. This formats diagnostics without changing accepted or draft state.
pub(super) fn error_text(error: EditorError) -> String {
    match error {
        EditorError::Validation(issue) => validation_text(issue),
        EditorError::InvalidDraft => "Correct the highlighted fields, or discard the invalid edits first.".into(),
        EditorError::StartupPending => {
            "Apply or discard startup timing before changing or exporting the project.".into()
        }
        EditorError::JsonPending => {
            "Apply or discard the pending JSON edits before changing or exporting the configuration.".into()
        }
        EditorError::PointerActive => "Finish or cancel the current placement before exporting.".into(),
        EditorError::ImportPending => "Wait for or cancel the current import before exporting.".into(),
        EditorError::RepairFieldFirst(field) => {
            let label = match field {
                RawField::Widget(_, WidgetField::GraphMinimum) => "Graph minimum",
                RawField::Widget(_, WidgetField::GraphMaximum) => "Graph maximum",
                RawField::Fuel(FuelField::Ratio) => "Stoichiometric ratio",
                RawField::Fuel(FuelField::Percent) => "Ethanol content",
                RawField::Fuel(FuelField::GasolineRatio) => "Gasoline ratio",
                RawField::Fuel(FuelField::EthanolRatio) => "Ethanol ratio",
                RawField::Fuel(FuelField::GasolineDensity) => "Gasoline density",
                RawField::Fuel(FuelField::EthanolDensity) => "Ethanol density",
                RawField::Fuel(FuelField::ReferenceCelsius) => "Reference temperature",
                RawField::Source(_, SourceField::Request) => "Request ID",
                RawField::Source(_, SourceField::Response) => "Response ID",
                RawField::Source(_, SourceField::PollMilliseconds) => "Poll period",
                RawField::Ble(_)
                | RawField::HistorySeconds(_)
                | RawField::Led { warning: _, field: _ }
                | RawField::ControlHoldMilliseconds
                | RawField::ViewName(_)
                | RawField::Widget(..)
                | RawField::Source(_, SourceField::FreshnessMilliseconds)
                | RawField::WarningPageMilliseconds
                | RawField::WarningColor { foreground: _ } => "the highlighted field",
            };
            format!(
                "Resolve the {label} edit before switching this setting. Repair any other highlighted fields too. Its \
                 current option and raw input remain available."
            )
        }
        EditorError::Parse(
            RawField::Widget(_, WidgetField::Color(_) | WidgetField::BandColor(_))
            | RawField::WarningColor { foreground: _ }
            | RawField::Led {
                field: LedField::Color,
                warning: _,
            },
        ) => "Enter a colour as #RRGGBB, for example #FF3048.".into(),
        EditorError::Parse(field) => format!("Correct {field:?}: enter a complete number before applying this change."),
        EditorError::LastView => "Keep at least one view.".into(),
        EditorError::ViewCapacity => "Up to eight views are supported.".into(),
        EditorError::WidgetCapacity => "Up to 64 widgets are supported.".into(),
        EditorError::StaleToken => "That action belongs to an older edit and was ignored.".into(),
        EditorError::TextCapacity | EditorError::RawTooLong => "Text exceeds the field limit.".into(),
        EditorError::Codec(ConfigError::Json { line, column }) => {
            format!("Invalid JSON at line {line}, column {column}. Check fields, types and duplicate keys.")
        }
        EditorError::LayoutCannotFit(view) => {
            format!(
                "View {view} cannot fit this shape with its current spans. Keep the current orientation or repair the \
                 layout."
            )
        }
        EditorError::Project(ProjectError::Orientation) => {
            "Splash artwork has a different shape. Reconvert the retained original for the effective Splash \
             orientation, or reimport the source."
                .into()
        }
        EditorError::Project(_) => {
            "Project or startup data is invalid, incomplete, oversized or failed its integrity checks. Current \
             accepted state was kept."
                .into()
        }
        EditorError::Codec(_) => "The file is invalid, incompatible, oversized or has a failed checksum.".into(),
        EditorError::MissingView(_)
        | EditorError::MissingWidget(_)
        | EditorError::InvalidIndex
        | EditorError::SelectionMismatch
        | EditorError::NoUndo
        | EditorError::NoRedo
        | EditorError::CounterExhausted
        | EditorError::JsonTooLong
        | EditorError::AmbiguousTarget
        | EditorError::RawCapacity
        | EditorError::FieldUnavailable
        | EditorError::SavedVersion
        | EditorError::Storage(_) => format!("Cannot apply this action: {error:?}."),
    }
}

/// Return the `ColorField` view for the captured `props` and their owner-bound callbacks.
pub(super) fn color_field(props: &ColorFieldProps) -> impl IntoView + use<> {
    let ColorFieldProps { ui, field, label } = *props;
    let focus_key = StoredValue::new(ui.editor.with_untracked(FieldCommit::begin));
    let binding = RwSignal::new(ui.editor.with_untracked(|editor| raw_binding(&ui, editor, field)));
    let effect = Effect::new(move |_| binding.set(ui.editor.with(|editor| raw_binding(&ui, editor, field))));
    on_cleanup(move || effect.stop());
    // CLIPPY-LOCAL V043 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for color_field (2 tags)"
    )]
    {
        view! {
            <div class="colour-control">
                <TextField ui field label/>
                <input type="color" disabled=move ||binding.get().is_none() aria-label=format!("Pick {label}")
                    prop:value=move || ui.editor.with(|editor|Color::parse(&raw_value(editor,field)).unwrap_or(Color(0)).hex().to_string())
                    on:focus=move |_|focus_key.set_value(ui.editor.with_untracked(FieldCommit::begin))
                    on:change=move |_|finish_field(&ui,focus_key,label)
                    on:input=move |event| {
                        if let Some(Some(token)) = binding.try_get_untracked() {
                            let value = event_target_value(&event);
                            let before=ui.editor.with_untracked(Editor::accepted_config_key);
                            ui.confirm_feedback(dispatch_raw(&ui,token,field,value));
                            focus_key.update_value(|commit|ui.editor.with_untracked(|editor|commit.observe(before,editor)));
                        }
                    }/>
            </div>
        }
    }
}

/// Return the `DiagnosticFocus` view with `ui` bound to this mount.
pub(super) fn diagnostic_focus(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V213 — DiagnosticFocus has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "DiagnosticFocus has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V214 — TypedBuilder emits an uninhabited missing-prop marker for DiagnosticFocus.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for DiagnosticFocus"
    )]
    // CLIPPY-LOCAL V215 — Leptos rebinds the DiagnosticFocus props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the DiagnosticFocus props while unpacking the generated builder"
    )]
    {
        /// Returns `ui`'s bounded issue navigation, preserving exact candidate/raw provenance.
        /// Unsupported locations remain read-only; JSON syntax errors offer the retained editor.
        #[component]
        fn DiagnosticFocus(
            /// Shared editor, diagnostic inspection and guarded field authority.
            ui: Ui
        ) -> impl IntoView {
            let syntax = move || {
                ui.editor.with(|editor| {
                    match editor.json_draft().map(|draft| draft.state()) {
                        Some(dashboard_configurator::json_draft::JsonState::SyntaxError {
                            line,
                            column,
                            message: _,
                        }) => Some((line, column)),
                        _ => None,
                    }
                })
            };
            let count = move || {
                ui.editor
                    .with(|editor| Registry::error_targets(editor).len())
                    .saturating_add(usize::from(syntax().is_some()))
            };
            // CLIPPY-LOCAL V036 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for DiagnosticFocus (6 tags)"
            )]
            {
                view! { <details class="error-navigation" hidden=move ||count()==0>
                        <summary>{move ||format!("{} configuration issues · inspect fields",count())}</summary>
                        <ul>{move ||ui.editor.with(|editor|Registry::error_targets(editor).into_iter().map(|link| {
                            let target=link.inspection;
                            let field=link.field;
                            // CLIPPY-LOCAL V037 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for DiagnosticFocus (3 tags)")]
                { view!{<li><button disabled=target.is_none() on:click=move |_|{
                                if let Some(focus_field)=field {workspaces::inspect(&ui,focus_field);return;}
                                if let Some(location_token)=target {command_palette::inspect_location(&ui,location_token);}
                            }>{link.path}</button><span>{link.label}</span></li>} }
                        }).collect_view())}</ul>
                        <p>{move ||syntax().map(|(line,column)|format!("Invalid JSON at line {line}, column {column}. Repair the retained JSON text or Discard."))}</p>
                        <button hidden=move ||syntax().is_none() on:click=move |_|json_editor::open(&ui)>"Repair JSON"</button>
                        <p>{move ||ui.editor.with(|editor| {
                            let omitted=match editor.json_draft().map(|draft|draft.state()) {
                                Some(dashboard_configurator::json_draft::JsonState::Candidate{report,config: _})=>report.omitted,
                                _=>editor.diagnostic().map_or(0, |draft|draft.validation_report().omitted),
                            };
                            if omitted>0 {format!("{omitted} more issues omitted from the bounded report")}else{String::new()}
                        })}</p>
                    </details> }
            }
        }

        view! { <DiagnosticFocus ui=*ui/> }
    }
}
