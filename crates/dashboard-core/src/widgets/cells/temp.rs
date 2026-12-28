//! Legacy temperature cell with optional canonical average and raw history.
use core::convert::Infallible;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::Text;

use super::{
    CellBounds,
    CellStyle,
    SensorDisplayData,
    label_color_for_bg,
    label_style_for_text,
    peak_highlight_for_text,
};
use crate::ui::{BLACK, CENTERED, LABEL_FONT, ORANGE, VALUE_FONT, VALUE_FONT_MEDIUM, WHITE};
use crate::widgets::cell_text;
use crate::widgets::primitives::{
    cell_bounds,
    draw_cell_background,
    draw_history_graph,
    draw_trend_arrow,
    draw_value_with_outline,
};

/// Celsius value rounding to four positive digits, switching to the narrower value font.
const TEMP_LARGE_VALUE_THRESHOLD: f32 = 999.5;

/// Returns whether `value` degrees Celsius is at least 999.5; NaN returns false.
/// This legacy heuristic is not general string fitting for negative/extreme inputs.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::temp_uses_medium_font;
/// assert!(!temp_uses_medium_font(999.4), "below rounding threshold");
/// assert!(temp_uses_medium_font(999.5), "four digits after rounding");
/// ```
#[inline]
#[must_use = "honor the selected value font"]
pub fn temp_uses_medium_font(value: f32) -> bool { value >= TEMP_LARGE_VALUE_THRESHOLD }

/// Large-font baseline offset in pixels relative to the cell's vertical center.
const TEMP_VALUE_Y_LARGE: i32 = -12;

/// Medium-font baseline offset in pixels relative to the cell's vertical center.
const TEMP_VALUE_Y_MEDIUM: i32 = -10;

/// Draws `label`, current `temp` and `max_temp` in Celsius with `state` trend, peak, history
/// and optional average into clipped `display` at `bounds`. `style` controls fill and statistic contrast.
///
/// Supply a fitting label. Labels longer than 320 bytes suppress the entire draw.
///
/// Supply qualified values and fitting geometry. Invalid [`CellBounds`] leave the target unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::{CellBounds, CellStyle, SensorDisplayData, draw_temp_cell};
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
/// draw_temp_cell(
///     &mut St7789Renderer::new(&mut frame),
///     CellBounds {
///         left: 0,
///         top: 26,
///         width: 80,
///         height: 107,
///     },
///     "OIL",
///     85.0,
///     102.0,
///     &state,
///     CellStyle {
///         background: Rgb565::WHITE,
///         critical: false,
///     },
/// );
/// assert_eq!(
///     frame.as_slice().get(17924..17926),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "white inset at (2, 28)"
/// );
/// ```
#[inline]
pub fn draw_temp_cell<D>(
    display: &mut D,
    bounds: CellBounds,
    label: &str,
    temp: f32,
    max_temp: f32,
    state: &SensorDisplayData<'_>,
    style: CellStyle,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let CellBounds {
        left,
        top,
        width,
        height,
    } = bounds;
    let Some(area) = cell_bounds(left, top, width, height) else {
        return;
    };
    if width < 16 || label.len() > 320 {
        return;
    }
    draw_cell_background(display, left, top, width, height, style.background);

    let base_text = label_color_for_bg(style.background);
    let label_style = label_style_for_text(base_text);
    let peak_color = peak_highlight_for_text(base_text);

    let center_x = area.top_left.x.strict_add(width.strict_div(2).cast_signed());
    let center_y = area.top_left.y.strict_add(height.strict_div(2).cast_signed());
    let value_x = center_x;

    let label_x = center_x;

    let Ok(_) = Text::with_text_style(
        label,
        Point::new(label_x, area.top_left.y.strict_add(14)),
        label_style,
        CENTERED,
    )
    .draw(display);

    if let Some(rising) = state.trend {
        let Ok(label_width) = i32::try_from(label.len()) else {
            return;
        };
        let arrow_x = label_x.strict_add(label_width.strict_mul(3)).strict_add(8);
        draw_trend_arrow(display, arrow_x, area.top_left.y.strict_add(10), rising, base_text);
    }

    let [current, average, maximum, ..] = cell_text::temperature(temp, max_temp, state.average).0;
    let value_color = if state.is_new_peak { peak_color } else { base_text };

    let (value_font, value_y_offset) = if temp_uses_medium_font(temp) {
        (VALUE_FONT_MEDIUM, TEMP_VALUE_Y_MEDIUM)
    } else {
        (VALUE_FONT, TEMP_VALUE_Y_LARGE)
    };

    draw_value_with_outline(
        display,
        &current,
        Point::new(value_x, center_y.strict_add(value_y_offset)),
        value_font,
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
        Rectangle::new(Point::new(graph_x, graph_y), Size::new(graph_w, graph_h)),
        state.history,
        state.history.bounds(),
        |_| graph_line_color,
    );

    let avg_color = if base_text == BLACK {
        BLACK
    } else if style.critical {
        WHITE
    } else {
        ORANGE
    };
    let avg_style = MonoTextStyle::new(LABEL_FONT, avg_color);

    let max_style = avg_style;

    if state.average.is_some() {
        let Ok(_) = Text::with_text_style(
            &average,
            Point::new(
                center_x,
                area.top_left.y.strict_add(height.cast_signed()).strict_sub(22),
            ),
            avg_style,
            CENTERED,
        )
        .draw(display);
    }

    let max_pos = Point::new(center_x, area.top_left.y.strict_add(height.cast_signed()).strict_sub(6));
    let max_text = Text::with_text_style(&maximum, max_pos, max_style, CENTERED);

    let Ok(_) = max_text.draw(display);
}
