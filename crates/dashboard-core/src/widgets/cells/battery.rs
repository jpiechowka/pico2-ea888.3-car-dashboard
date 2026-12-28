//! Legacy voltage cell; caller provides clipping and already qualified statistics.
use core::convert::Infallible;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

use super::{SensorDisplayData, label_color_for_bg, label_style_for_text, peak_highlight_for_text};
use crate::ui::{BLACK, CENTERED, LABEL_FONT, ORANGE, VALUE_FONT_MEDIUM, WHITE};
use crate::widgets::cell_text;
use crate::widgets::primitives::{
    cell_bounds,
    draw_cell_background,
    draw_history_graph,
    draw_trend_arrow,
    draw_value_with_outline,
};

/// Draws voltage/extrema/history into `display` at pixel `left`, `top`, width `width` and
/// height `height`, with `voltage`, `min_voltage`, `max_voltage` in volts and `state`
/// providing trend/peak/history.
///
///
/// Uses `bg_color`; `is_critical` chooses contrast
/// for extrema text. Caller supplies bounded panel
/// coordinates, `width >= 16`, adequate legacy-cell height and a clipped target;
/// invalid geometry leaves the target unchanged.
/// Origins and dimensions must be at most 320 pixels. Width must be at least 16.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::{SensorDisplayData, draw_batt_cell};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let state = SensorDisplayData {
///     trend: None,
///     is_new_peak: false,
///     history: snapshot.sensor(SensorId::Oil).history(),
///     average: None,
/// };
/// let mut frame = FrameBuffer::new();
/// draw_batt_cell(
///     &mut St7789Renderer::new(&mut frame),
///     0,
///     26,
///     80,
///     107,
///     13.8,
///     12.0,
///     14.2,
///     &state,
///     Rgb565::RED,
///     false,
/// );
/// assert_eq!(
///     frame.as_slice().get(17924..17926),
///     Some([0xF8_u8, 0].as_slice()),
///     "red inset at (2, 28)"
/// );
/// ```
#[inline]
pub fn draw_batt_cell<D>(
    display: &mut D,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    voltage: f32,
    min_voltage: f32,
    max_voltage: f32,
    state: &SensorDisplayData<'_>,
    bg_color: Rgb565,
    is_critical: bool,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(area) = cell_bounds(left, top, width, height) else {
        return;
    };
    if width < 16 {
        return;
    }
    let [value, low, high, ..] = cell_text::battery(voltage, min_voltage, max_voltage).0;
    draw_cell_background(display, left, top, width, height, bg_color);

    let base_text = label_color_for_bg(bg_color);
    let label_style = label_style_for_text(base_text);
    let peak_color = peak_highlight_for_text(base_text);

    let center_x = area.top_left.x.strict_add(width.strict_div(2).cast_signed());
    let center_y = area.top_left.y.strict_add(height.strict_div(2).cast_signed());
    let value_x = center_x;

    let Ok(_) = Text::with_text_style(
        "ECU V",
        Point::new(center_x, area.top_left.y.strict_add(14)),
        label_style,
        CENTERED,
    )
    .draw(display);

    if let Some(rising) = state.trend {
        draw_trend_arrow(
            display,
            center_x.strict_add(20),
            area.top_left.y.strict_add(10),
            rising,
            base_text,
        );
    }

    let value_color = if state.is_new_peak { peak_color } else { base_text };

    draw_value_with_outline(
        display,
        &value,
        Point::new(value_x, center_y.strict_sub(7)),
        VALUE_FONT_MEDIUM,
        value_color,
        CENTERED,
    );

    let graph_y = center_y.strict_add(4);
    let graph_h = 20_u32;
    let graph_w = width.strict_sub(16);
    let graph_x = area.top_left.x.strict_add(8);

    let graph_line_color = base_text;
    draw_history_graph(
        display,
        graph_x,
        graph_y,
        graph_w,
        graph_h,
        state.history,
        state.history.bounds(),
        |_| graph_line_color,
    );

    let minmax_color = if base_text == BLACK {
        BLACK
    } else if is_critical {
        WHITE
    } else {
        ORANGE
    };
    let minmax_style = MonoTextStyle::new(LABEL_FONT, minmax_color);

    let Ok(_) = Text::with_text_style(
        &low,
        Point::new(
            center_x,
            area.top_left.y.strict_add(height.cast_signed()).strict_sub(18),
        ),
        minmax_style,
        CENTERED,
    )
    .draw(display);

    let Ok(_) = Text::with_text_style(
        &high,
        Point::new(center_x, area.top_left.y.strict_add(height.cast_signed()).strict_sub(8)),
        minmax_style,
        CENTERED,
    )
    .draw(display);
}
