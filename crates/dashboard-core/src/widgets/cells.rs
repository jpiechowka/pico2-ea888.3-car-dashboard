//! Legacy fixed-grid cell renderers; the configured renderer supplies its own bounded lanes.
/// Voltage/current-extrema and history cell drawing.
mod battery;
/// Relative boost and alternate-unit/easter-egg drawing.
mod boost;
/// Lambda and explicitly assumed gasoline-equivalent AFR drawing.
mod lambda;
/// Temperature, optional average and extrema drawing.
mod temp;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;

pub use self::battery::draw_batt_cell;
pub use self::boost::draw_boost_cell;
pub use self::lambda::draw_lambda_cell;
pub use self::temp::{draw_temp_cell, temp_uses_medium_font};
use crate::history::HistoryView;
use crate::ui::colors::readable_foreground;
use crate::ui::{
    BLACK,
    LABEL_STYLE_BLACK,
    LABEL_STYLE_WHITE,
    VALUE_FONT,
    VALUE_STYLE_BLACK,
    VALUE_STYLE_WHITE,
    WHITE,
    YELLOW,
};

/// Borrowed acquisition statistics for a synchronous legacy cell draw.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::SensorDisplayData;
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let state = SensorDisplayData {
///     trend: None,
///     is_new_peak: false,
///     history: snapshot.sensor(SensorId::Oil).history(),
///     average: None,
/// };
/// assert!(state.average.is_none(), "no average before acquisition");
/// assert!(
///     state.history.bounds().is_none(),
///     "empty history has no extrema"
/// );
/// ```
#[derive(Debug)]
pub struct SensorDisplayData<'samples> {
    /// `Some(true)` rising, `Some(false)` falling, `None` no eligible trend arrow.
    pub trend: Option<bool>,
    /// Caller-computed current peak-highlight visibility; no timing state is updated here.
    pub is_new_peak: bool,
    /// Raw canonical elapsed-time history, including missing-value gaps.
    pub history: HistoryView<'samples>,
    /// Optional canonical mean; only temperature cells display it.
    pub average: Option<f32>,
}

/// Returns black/white foreground selected by shared RGB565 luma for `bg_color`.
///
/// Black cell backgrounds use light text before and after a popup. See
/// [`scene_cell_order_and_overlay_removal_match_a_fresh_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/dashboard_scene.rs).
fn label_color_for_bg(bg_color: Rgb565) -> Rgb565 { readable_foreground(bg_color) }

#[inline]
/// Returns yellow for white `base_text`, otherwise black, to mark a recent peak.
///
/// White base text selects a yellow peak in a black cell. See
/// [`scene_cell_order_and_overlay_removal_match_a_fresh_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/dashboard_scene.rs).
fn peak_highlight_for_text(base_text: Rgb565) -> Rgb565 { if base_text == WHITE { YELLOW } else { BLACK } }

#[inline]
/// Returns the shared white label style only for white `base_text`, otherwise black.
///
/// The 13.8 V black cell keeps its white label across popup removal. See
/// [`scene_cell_order_and_overlay_removal_match_a_fresh_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/dashboard_scene.rs).
fn label_style_for_text(base_text: Rgb565) -> MonoTextStyle<'static, Rgb565> {
    if base_text == WHITE {
        LABEL_STYLE_WHITE
    } else {
        LABEL_STYLE_BLACK
    }
}

/// Returns the transparent large-value style in `color`, reusing fixed black/white styles when possible.
///
/// A reading in bar retains its maximum label. See
/// [`bar_peak_label_is_preserved`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/ui_contract.rs).
fn value_style_for_color(color: Rgb565) -> MonoTextStyle<'static, Rgb565> {
    if color == WHITE {
        VALUE_STYLE_WHITE
    } else if color == BLACK {
        VALUE_STYLE_BLACK
    } else {
        MonoTextStyle::new(VALUE_FONT, color)
    }
}
