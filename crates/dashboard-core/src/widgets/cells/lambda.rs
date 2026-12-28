//! Legacy lambda cell with an explicitly assumed 14.7 gasoline-equivalent AFR reference.
use core::convert::Infallible;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

use super::{SensorDisplayData, label_color_for_bg, label_style_for_text};
use crate::ui::{BLACK, CENTERED, LABEL_FONT, VALUE_FONT};
use crate::widgets::cell_text;
use crate::widgets::primitives::{cell_bounds, draw_cell_background, draw_history_graph, draw_value_with_outline};

/// Draws lambda-ratio `lambda` and `state` raw history into `display` at bounded
/// panel `left`, `top`, width `width`, height `height`.
///
/// `shake_offset` shifts only the value;
/// `bg_override` selects background or defaults black.
///
/// Caller supplies qualified values, `width >= 16`, fitting legacy-cell geometry and
/// clipping; invalid geometry leaves the target unchanged.
/// Origins and dimensions must be at most 320 pixels. Width must be at least 16.
/// Shake outside `-320..=320` leaves the target unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::{SensorDisplayData, draw_lambda_cell};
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
/// draw_lambda_cell(
///     &mut St7789Renderer::new(&mut frame),
///     0,
///     26,
///     80,
///     107,
///     1.0,
///     &state,
///     0,
///     Some(Rgb565::RED),
/// );
/// assert_eq!(
///     frame.as_slice().get(17924..17926),
///     Some([0xF8_u8, 0].as_slice()),
///     "red override at (2, 28)"
/// );
/// ```
#[inline]
pub fn draw_lambda_cell<D>(
    display: &mut D,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    lambda: f32,
    state: &SensorDisplayData<'_>,
    shake_offset: i32,
    bg_override: Option<Rgb565>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(area) = cell_bounds(left, top, width, height) else {
        return;
    };
    if width < 16 || !(-320_i32..=320_i32).contains(&shake_offset) {
        return;
    }
    let bg_color = bg_override.unwrap_or(BLACK);
    let [ratio, afr, status, ..] = cell_text::lambda(lambda).0;

    let text_color = label_color_for_bg(bg_color);
    let label_style = label_style_for_text(text_color);

    draw_cell_background(display, left, top, width, height, bg_color);

    let center_x = area.top_left.x.strict_add(width.strict_div(2).cast_signed());
    let center_y = area.top_left.y.strict_add(height.strict_div(2).cast_signed());
    let value_x = center_x.strict_add(shake_offset);

    let Ok(_) = Text::with_text_style(
        "LAMBDA",
        Point::new(center_x, area.top_left.y.strict_add(14)),
        label_style,
        CENTERED,
    )
    .draw(display);

    draw_value_with_outline(
        display,
        &ratio,
        Point::new(value_x, center_y.strict_sub(14)),
        VALUE_FONT,
        text_color,
        CENTERED,
    );

    let Ok(_) = Text::with_text_style(
        &afr,
        Point::new(center_x, center_y.strict_add(5)),
        label_style,
        CENTERED,
    )
    .draw(display);

    let graph_y = center_y.strict_add(14);
    let graph_h = 16_u32;
    let graph_w = width.strict_sub(16);
    let graph_x = area.top_left.x.strict_add(8);

    let graph_line_color = text_color;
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

    let status_style = MonoTextStyle::new(LABEL_FONT, text_color);
    let Ok(_) = Text::with_text_style(
        &status,
        Point::new(center_x, area.top_left.y.strict_add(height.cast_signed()).strict_sub(8)),
        status_style,
        CENTERED,
    )
    .draw(display);
}
