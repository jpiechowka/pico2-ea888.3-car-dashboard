//! Legacy relative-boost cell with explicit alternate units and optional decorative feedback.
use core::convert::Infallible;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

use super::value_style_for_color;
use crate::ui::{BLACK, CENTERED, LABEL_FONT, LABEL_STYLE_ORANGE, LABEL_STYLE_WHITE, PINK, WHITE};
use crate::widgets::cell_text;
use crate::widgets::primitives::{cell_bounds, draw_cell_background};

/// Draws into `display` at bounded panel pixel `left`, `top`, width `width`, height `height`.
///
/// `boost_bar` and `max_boost` are relative bar; `show_psi` selects primary units.
/// `show_easter_egg` replaces maximum text with decorative feedback whose colors
/// follow `blink_on`; `shake_offset` moves only the primary value horizontally.
///
/// Caller supplies fitting geometry/values and clipping.
/// Origins and dimensions must be at most 320 pixels. Width must be at least 16.
/// Shake outside `-320..=320` leaves the target unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_boost_cell;
/// let mut frame = FrameBuffer::new();
/// draw_boost_cell(
///     &mut St7789Renderer::new(&mut frame),
///     0,
///     26,
///     80,
///     107,
///     1.5,
///     2.0,
///     false,
///     false,
///     false,
///     0,
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[255_u8, 255_u8]),
///     "white boost lettering"
/// );
/// ```
#[inline]
pub fn draw_boost_cell<D>(
    display: &mut D,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    boost_bar: f32,
    max_boost: f32,
    show_psi: bool,
    show_easter_egg: bool,
    blink_on: bool,
    shake_offset: i32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(area) = cell_bounds(left, top, width, height) else {
        return;
    };
    if width < 16 || !(-320_i32..=320_i32).contains(&shake_offset) {
        return;
    }
    draw_cell_background(display, left, top, width, height, BLACK);

    let center_x = area.top_left.x.strict_add(width.strict_div(2).cast_signed());
    let center_y = area.top_left.y.strict_add(height.strict_div(2).cast_signed());
    let value_x = center_x.strict_add(shake_offset);

    let Ok(_) = Text::with_text_style(
        "BOOST REL",
        Point::new(center_x, area.top_left.y.strict_add(14)),
        LABEL_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);

    let [value, alternate, maximum, ..] = cell_text::boost(boost_bar, max_boost, show_psi).0;
    let value_color = if show_easter_egg {
        if blink_on { PINK } else { WHITE }
    } else {
        WHITE
    };
    let value_style = value_style_for_color(value_color);
    let Ok(_) = Text::with_text_style(
        &value,
        Point::new(value_x, center_y.strict_sub(8)),
        value_style,
        CENTERED,
    )
    .draw(display);

    let unit_label = if show_psi { "PSI" } else { "BAR" };
    let Ok(_) = Text::with_text_style(
        unit_label,
        Point::new(center_x, center_y.strict_add(10)),
        LABEL_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);

    let Ok(_) = Text::with_text_style(
        &alternate,
        Point::new(center_x, center_y.strict_add(22)),
        LABEL_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);

    if show_easter_egg {
        let easter_color = if blink_on { WHITE } else { PINK };
        let easter_style = MonoTextStyle::new(LABEL_FONT, easter_color);
        let Ok(_) = Text::with_text_style(
            "Fast AF Boi!",
            Point::new(center_x, area.top_left.y.strict_add(height.cast_signed()).strict_sub(8)),
            easter_style,
            CENTERED,
        )
        .draw(display);
    } else {
        let Ok(_) = Text::with_text_style(
            &maximum,
            Point::new(center_x, area.top_left.y.strict_add(height.cast_signed()).strict_sub(8)),
            LABEL_STYLE_ORANGE,
            CENTERED,
        )
        .draw(display);
    }
}

#[cfg(test)]
/// Legacy cell position and per-frame shake admission.
mod tests {
    use embedded_graphics::mock_display::MockDisplay;

    use super::{Rgb565, draw_boost_cell};
    /// # Panics
    /// Panics if a malformed shake reaches glyph or background drawing.
    #[test]
    fn excessive_shake_is_inert() {
        let mut target = MockDisplay::<Rgb565>::new();
        draw_boost_cell(&mut target, 0, 0, 60, 60, 1.0, 2.0, false, true, true, i32::MAX);
        assert!(target.affected_area().is_zero_sized(), "unexpected cell background");
    }
}
