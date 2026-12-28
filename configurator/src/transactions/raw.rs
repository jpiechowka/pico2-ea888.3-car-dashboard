//! Raw field applicability and parsing; acceptance and history belong to Editor.
use dashboard_config::{Band, Widget};

use super::{
    Color,
    Config,
    DensityReference,
    EditorError,
    Field,
    Fuel,
    FuelField,
    GraphRange,
    Poll,
    RawField,
    Route,
    Selection,
    SourceField,
    ValidationError,
    WidgetField,
    bounded,
    view_index,
    widget_index,
};

/// Returns whether `field` exists and applies to `config`, independent of current UI selection.
/// Missing/ambiguous owners, unavailable variants and out-of-range bands return editor errors.
///
/// # Errors
///
/// Rejects an absent owner, unsupported field or unavailable subfield.
///
/// An automatic graph cannot acquire fixed-range repair controls.
/// See [`inspected_raw_authority_rechecks_index_ambiguity_missing_owner_applicability_and_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/transactions.rs).
pub(super) fn check_raw_available(
    config: &Config,
    field: RawField,
) -> Result<(), EditorError> {
    // Availability is independent of current selection. Reuse the same target
    // checks as text entry without treating navigation as a variant change.
    let selection = match field {
        RawField::Widget(id, _) => {
            Selection {
                view: config
                    .widgets
                    .get(widget_index(config, id)?)
                    .ok_or(EditorError::InvalidIndex)?
                    .view,
                widget: Some(id),
            }
        }
        RawField::ViewName(view) => Selection { view, widget: None },
        RawField::Ble(_)
        | RawField::HistorySeconds(_)
        | RawField::Led { warning: _, field: _ }
        | RawField::ControlHoldMilliseconds
        | RawField::Fuel(_)
        | RawField::Source(..)
        | RawField::WarningPageMilliseconds
        | RawField::WarningColor { foreground: _ } => {
            Selection {
                view: config.boot_view,
                widget: None,
            }
        }
    };
    check_raw_target(config, selection, field)
}

/// Returns whether `target` is applicable in `config` and owned by `selection` where ownership is required.
///
/// Rejects missing/ambiguous IDs, mismatched selection, absent bands and inactive variants; does not validate values.
///
/// # Errors
///
/// Rejects mismatched selection, unavailable owners and inapplicable controls.
///
/// A selected widget may retain invalid graph input but an ambiguous ID cannot be rebound.
/// See [`inspected_raw_authority_rechecks_index_ambiguity_missing_owner_applicability_and_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/transactions.rs).
pub(super) fn check_raw_target(
    config: &Config,
    selection: Selection,
    target: RawField,
) -> Result<(), EditorError> {
    match target {
        RawField::ViewName(id) => {
            let index = view_index(config, id)?;
            if selection.view != config.views.get(index).ok_or(EditorError::InvalidIndex)?.id {
                return Err(EditorError::SelectionMismatch);
            }
        }
        RawField::Widget(id, field) => {
            let widget = config
                .widgets
                .get(widget_index(config, id)?)
                .ok_or(EditorError::InvalidIndex)?;
            if selection.widget != Some(id) || selection.view != widget.view {
                return Err(EditorError::SelectionMismatch);
            }
            if let WidgetField::BandMinimum(i)
            | WidgetField::BandMaximum(i)
            | WidgetField::BandLabel(i)
            | WidgetField::BandColor(i) = field
                && usize::from(i) >= widget.advanced.bands().len()
            {
                return Err(EditorError::FieldUnavailable);
            }
            if matches!(field, WidgetField::GraphMinimum | WidgetField::GraphMaximum)
                && !matches!(widget.display.graph_range, GraphRange::Fixed { min: _, max: _ })
            {
                return Err(EditorError::FieldUnavailable);
            }
        }
        RawField::Fuel(field) => {
            let valid = match config.fuel {
                Fuel::Stoichiometric { ratio: _ } => field == FuelField::Ratio,
                Fuel::MassBlend { inputs, origin: _ } | Fuel::VolumeBlend { inputs, origin: _ } => {
                    match field {
                        FuelField::Ratio => false,
                        FuelField::ReferenceCelsius => {
                            matches!(inputs.density_reference, DensityReference::CommonCelsius(_))
                        }
                        FuelField::Percent
                        | FuelField::GasolineRatio
                        | FuelField::EthanolRatio
                        | FuelField::GasolineDensity
                        | FuelField::EthanolDensity => true,
                    }
                }
                Fuel::EquivalentGasoline => false,
            };
            if !valid {
                return Err(EditorError::FieldUnavailable);
            }
        }
        RawField::Source(channel, field) => {
            let source = config.sources.get(channel.index()).ok_or(EditorError::InvalidIndex)?;
            match field {
                SourceField::Request | SourceField::Response
                    if !matches!(
                        source.route,
                        Route::Physical11 {
                            request: _,
                            response: _
                        }
                    ) =>
                {
                    return Err(EditorError::FieldUnavailable);
                }
                SourceField::PollMilliseconds if matches!(source.poll, Poll::Off) => {
                    return Err(EditorError::FieldUnavailable);
                }
                SourceField::PollMilliseconds
                | SourceField::Request
                | SourceField::Response
                | SourceField::FreshnessMilliseconds => {}
            }
        }
        RawField::ControlHoldMilliseconds
        | RawField::WarningPageMilliseconds
        | RawField::WarningColor { foreground: _ }
        | RawField::HistorySeconds(_)
        | RawField::Led { warning: _, field: _ }
        | RawField::Ble(_) => {}
    }
    Ok(())
}

/// Parses `text` for `field` on widget `id` in candidate `config` and returns unit.
///
/// # Errors
///
/// Rejects a missing widget or band, invalid numeric or colour text, excess labels and inactive ranges.
///
/// A corrected second band maximum remains attached to its band after deletion.
/// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/transactions.rs).
pub(super) fn apply_widget(
    config: &mut Config,
    id: u16,
    field: WidgetField,
    text: &str,
) -> Result<(), EditorError> {
    let parse_error = || EditorError::Parse(RawField::Widget(id, field));
    let number = || text.trim().parse::<f32>().map_err(|_cause| parse_error());
    let integer = || text.trim().parse::<u16>().map_err(|_cause| parse_error());

    let slot = widget_index(config, id)?;
    let widget = config.widgets.get_mut(slot).ok_or(EditorError::InvalidIndex)?;
    match field {
        WidgetField::SmoothingMilliseconds => widget.advanced.smoothing_ms = integer()?,
        WidgetField::PeakHoldMilliseconds => widget.advanced.peak_hold_ms = integer()?,
        WidgetField::Reference => widget.advanced.reference = number()?,
        WidgetField::WarningTriggerHigh => widget.warning.advanced.trigger_high = number()?,
        WidgetField::WarningClearHigh => widget.warning.advanced.clear_high = number()?,
        WidgetField::WarningSnoozeSeconds => widget.warning.advanced.snooze_s = integer()?,
        WidgetField::BandMinimum(index) => {
            update_band(widget, index, |band| {
                band.min = number()?;
                Ok(())
            })?;
        }
        WidgetField::BandMaximum(index) => {
            update_band(widget, index, |band| {
                band.max = number()?;
                Ok(())
            })?;
        }
        WidgetField::BandColor(index) => {
            update_band(widget, index, |band| {
                band.color = Color::parse(text).ok_or_else(parse_error)?;
                Ok(())
            })?;
        }
        WidgetField::BandLabel(index) => {
            let view = widget.view;
            let channel = widget.channel.scalar();
            update_band(widget, index, |band| {
                band.set_label(text).map_err(|code| {
                    EditorError::Validation(ValidationError {
                        code,
                        field: Field::BandLabel(index),
                        widget: Some(id),
                        view: Some(view),
                        channel,
                    })
                })
            })?;
        }
        WidgetField::Label => widget.label = bounded(text)?,
        WidgetField::Decimals => widget.display.decimals = text.trim().parse().map_err(|_cause| parse_error())?,
        WidgetField::Color(role) => role.set(&mut widget.colors, Color::parse(text).ok_or_else(parse_error)?),
        WidgetField::GaugeMinimum => widget.gauge.min = number()?,
        WidgetField::GaugeMaximum => widget.gauge.max = number()?,
        WidgetField::GraphMinimum | WidgetField::GraphMaximum => {
            let GraphRange::Fixed {
                ref mut min,
                ref mut max,
            } = widget.display.graph_range
            else {
                return Err(EditorError::FieldUnavailable);
            };
            if field == WidgetField::GraphMinimum {
                *min = number()?;
            } else {
                *max = number()?;
            }
        }
        WidgetField::WarningMessage => widget.warning.message = bounded(text)?,
        WidgetField::WarningTrigger => widget.warning.trigger = number()?,
        WidgetField::WarningClear => widget.warning.clear = number()?,
        WidgetField::WarningLoad => widget.warning.min_load_percent = number()?,
        WidgetField::WarningOn => widget.warning.on_ms = integer()?,
        WidgetField::WarningOff => widget.warning.off_ms = integer()?,
    }
    Ok(())
}

/// Applies `update` to the band at `index` and returns unit after replacing the list on `widget`.
///
/// # Errors
///
/// An absent band or a rejected edit leaves the widget untouched.
///
/// Removing band zero and editing the survivor preserves the original undo entry.
/// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/transactions.rs).
fn update_band<Update>(
    widget: &mut Widget,
    index: u8,
    update: Update,
) -> Result<(), EditorError>
where
    Update: FnOnce(&mut Band) -> Result<(), EditorError>,
{
    let mut bands = widget.advanced.bands().to_vec();
    update(bands.get_mut(usize::from(index)).ok_or(EditorError::FieldUnavailable)?)?;
    widget.advanced.set_bands(&bands).map_err(EditorError::Validation)
}
