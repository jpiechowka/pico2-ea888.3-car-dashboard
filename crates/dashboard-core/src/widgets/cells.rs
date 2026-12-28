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

/// Unsigned legacy cell geometry, before any clipping by the caller.
///
/// The four legacy cell renderers reject origins or sizes above 320 pixels
/// and widths below 16 pixels. Callers must reserve enough height for text.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::CellBounds;
/// let cell = CellBounds {
///     left: 80,
///     top: 26,
///     width: 80,
///     height: 107,
/// };
/// assert_eq!(
///     cell.top.strict_add(cell.height),
///     133,
///     "second row starts after the header and first row"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellBounds {
    /// Left edge in pixels from the panel's left edge.
    pub left: u32,
    /// Top edge in pixels below the panel's top edge.
    pub top: u32,
    /// Horizontal span in pixels, including the inset.
    pub width: u32,
    /// Vertical span in pixels, including the inset.
    pub height: u32,
}

/// Background and statistic contrast of a temperature or voltage cell.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::history::History;
/// use dashboard_core::widgets::{CellBounds, CellStyle, SensorDisplayData, draw_temp_cell};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let style = CellStyle {
///     background: Rgb565::BLACK,
///     critical: true,
/// };
/// let history = History::new(10);
/// let state = SensorDisplayData {
///     trend: None,
///     is_new_peak: false,
///     history: history.view(),
///     average: None,
/// };
/// let bounds = CellBounds {
///     left: 0,
///     top: 26,
///     width: 80,
///     height: 107,
/// };
/// let mut frame = FrameBuffer::new();
/// draw_temp_cell(
///     &mut St7789Renderer::new(&mut frame),
///     bounds,
///     "OIL",
///     85.0,
///     95.0,
///     &state,
///     style,
/// );
/// assert!(
///     frame
///         .as_slice()
///         .get(75520..81920)
///         .is_some_and(|rows| rows.as_chunks::<2>().0.contains(&[255_u8, 255_u8])),
///     "white maximum during an alarm"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellStyle {
    /// RGB565 fill for this frame, including any warning blink.
    pub background: Rgb565,
    /// Use white statistics instead of orange on a dark background during an alarm.
    pub critical: bool,
}

/// Primary unit and per-frame visual effects for legacy relative boost.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::{BoostDisplay, CellBounds, draw_boost_cell};
/// let options = BoostDisplay {
///     show_psi: true,
///     show_easter_egg: false,
///     blink_on: true,
///     shake_offset: 0,
/// };
/// let bounds = CellBounds {
///     left: 0,
///     top: 26,
///     width: 80,
///     height: 107,
/// };
/// let mut frame = FrameBuffer::new();
/// draw_boost_cell(
///     &mut St7789Renderer::new(&mut frame),
///     bounds,
///     1.0,
///     2.0,
///     options,
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[0xFC_u8, 0]),
///     "a blink alone preserves the orange maximum"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoostDisplay {
    /// Show PSI as primary and bar as secondary when true, the reverse otherwise.
    pub show_psi: bool,
    /// Replace the maximum label with decorative text.
    pub show_easter_egg: bool,
    /// Highlight the primary reading during decorative feedback. Ignored for a maximum label.
    pub blink_on: bool,
    /// Horizontal primary-value shift in pixels. Outside -320..=320 the entire draw is inert.
    pub shake_offset: i32,
}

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
