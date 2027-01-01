//! Bounded feedback and warning overlay rendering.
//!
//! Centered native-panel overlays. Drawing never starts feedback timers or acknowledges presentation.
//! Callers supply native 320x240/240x320 targets and bounded labels; the pixel target is infallible.
use core::convert::Infallible;
use core::fmt::Write as _;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_4X6, FONT_6X10, FONT_10X20};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::Text;

use super::cell_text;
use super::primitives::translated;
use crate::backlight::Brightness;
use crate::configured_scene::panel_color;
use crate::cylinders::Cylinder;
use crate::redraw::FpsMode;
use crate::samples::SensorId;
use crate::ui::{CENTERED, LABEL_FONT, RED, TITLE_STYLE_WHITE, WHITE};
use crate::view_state::WarningPage;

/// Transparent red 10x20 warning text for the white-background blink phase.
const TITLE_STYLE_RED: MonoTextStyle<'static, Rgb565> = MonoTextStyle::new(&FONT_10X20, RED);

/// Return the center of the origin-based dashboard viewport of pixel `size`.
/// Halving before signed conversion preserves a positive coordinate on both axes.
///
/// Portrait reset feedback centers at (120, 160). See
/// [`portrait_popups_are_centered_on_actual_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
const fn center(size: Size) -> Point {
    Point::new(
        size.width.strict_div(2).cast_signed(),
        size.height.strict_div(2).cast_signed(),
    )
}

/// Draw a three pixel `border` and opaque `fill` at `mid` on `display`.
/// The supplied `size` is the interior in pixels, up to 210 by 130.
///
/// The view border remains centered on a 240 by 320 panel. See
/// [`portrait_popups_are_centered_on_actual_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
fn panel<D>(
    display: &mut D,
    mid: Point,
    size: Size,
    border: Rgb565,
    fill: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let origin = translated(
        mid,
        size.width.strict_div(2).cast_signed().strict_neg(),
        size.height.strict_div(2).cast_signed().strict_neg(),
    );
    // The full-width strips own all four corners. Side strips stop at the
    // interior's first and last rows, so every opaque pixel is written once.
    let horizontal = Size::new(size.width.strict_add(6), 3);
    let vertical = Size::new(3, size.height);
    for strip in [
        Rectangle::new(translated(origin, -3, -3), horizontal),
        Rectangle::new(translated(origin, -3, size.height.cast_signed()), horizontal),
        Rectangle::new(translated(origin, -3, 0), vertical),
        Rectangle::new(translated(origin, size.width.cast_signed(), 0), vertical),
    ] {
        let Ok(()) = display.fill_solid(&strip, border);
    }
    let Ok(()) = display.fill_solid(&Rectangle::new(origin, size), fill);
}

/// Draws centered MIN/AVG/MAX RESET feedback into `display`; caller must first
/// establish the producer's reset result. Drawing itself does not reset statistics.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_reset_popup;
/// let mut frame = FrameBuffer::new();
/// draw_reset_popup(&mut St7789Renderer::new(&mut frame));
/// assert_eq!(
///     frame.as_slice().get(55814..55816),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "reset border top left"
/// );
/// ```
#[inline]
pub fn draw_reset_popup<D>(display: &mut D)
where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mid = center(display.bounding_box().size);
    panel(display, mid, Size::new(180, 60), WHITE, RED);
    let Ok(_) = Text::with_text_style("MIN/AVG/MAX", translated(mid, 0, -5), TITLE_STYLE_WHITE, CENTERED).draw(display);
    let Ok(_) = Text::with_text_style("RESET", translated(mid, 0, 15), TITLE_STYLE_WHITE, CENTERED).draw(display);
}

/// Draws bounded single-line `label` in a centered 140x50 interior on `display`.
/// Caller supplies text fitting the 10x20 font; this compatibility helper does not truncate it.
///
/// Clearing the PSI popup restores the entire underlying scene. See
/// [`scene_cell_order_and_overlay_removal_match_a_fresh_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/dashboard_scene.rs).
fn draw_compact_popup<D>(
    display: &mut D,
    label: &str,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mid = center(display.bounding_box().size);
    panel(display, mid, Size::new(140, 50), WHITE, RED);
    let Ok(_) = Text::with_text_style(label, translated(mid, 0, 5), TITLE_STYLE_WHITE, CENTERED).draw(display);
}

/// Draws the selected `fps_mode` label into `display` without changing measurement or mode state.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::widgets::draw_fps_toggle_popup;
/// let mut frame = FrameBuffer::new();
/// draw_fps_toggle_popup(&mut St7789Renderer::new(&mut frame), FpsMode::Combined);
/// assert_eq!(
///     frame.as_slice().get(59054..59056),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "FPS border top left"
/// );
/// ```
#[inline]
pub fn draw_fps_toggle_popup<D>(
    display: &mut D,
    fps_mode: FpsMode,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_compact_popup(display, fps_mode.label());
}

/// Draws BOOST PSI when `show_psi`, otherwise BOOST BAR, into `display`; no conversion state is mutated.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_boost_unit_popup;
/// let mut frame = FrameBuffer::new();
/// draw_boost_unit_popup(&mut St7789Renderer::new(&mut frame), true);
/// assert_eq!(
///     frame.as_slice().get(60980..60982),
///     Some([0xF8_u8, 0].as_slice()),
///     "boost interior top left"
/// );
/// ```
#[inline]
pub fn draw_boost_unit_popup<D>(
    display: &mut D,
    show_psi: bool,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_compact_popup(display, if show_psi { "BOOST: PSI" } else { "BOOST: BAR" });
}

/// Draws a legacy warning for `sensor` into `display`, using `blink_on` to swap
/// foreground/background. Caller owns qualified warning eligibility and blink timing.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::draw_critical_popup;
/// let mut frame = FrameBuffer::new();
/// draw_critical_popup(&mut St7789Renderer::new(&mut frame), SensorId::Oil, false);
/// assert_eq!(
///     frame.as_slice().get(54510..54512),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "inverted warning background"
/// );
/// ```
#[inline]
pub fn draw_critical_popup<D>(
    display: &mut D,
    sensor: SensorId,
    blink_on: bool,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mid = center(display.bounding_box().size);
    let (border, fill, text_style) = if blink_on {
        (WHITE, RED, TITLE_STYLE_WHITE)
    } else {
        (RED, WHITE, TITLE_STYLE_RED)
    };
    panel(display, mid, Size::new(210, 70), border, fill);
    let Ok(_) = Text::with_text_style("WARNING", translated(mid, 0, -8), text_style, CENTERED).draw(display);
    let Ok(_) = Text::with_text_style(sensor.label(), translated(mid, 0, 15), text_style, CENTERED).draw(display);
}

/// Draws requested `brightness` feedback into `display`; no PWM or completed-popup timer is changed.
///
/// # Examples
///
/// ```
/// use dashboard_core::backlight::Brightness;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_brightness_popup;
/// let mut frame = FrameBuffer::new();
/// draw_brightness_popup(&mut St7789Renderer::new(&mut frame), Brightness::Off);
/// assert_eq!(
///     frame.as_slice().get(92618..92620),
///     Some([0xF8_u8, 0].as_slice()),
///     "off confirmation interior bottom right"
/// );
/// ```
#[inline]
pub fn draw_brightness_popup<D>(
    display: &mut D,
    brightness: Brightness,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_compact_popup(display, brightness.label().as_str());
}

/// Draws validated, fitting view `name` into a centered 210x50 interior on `display`.
/// Caller owns selection and label admission; this helper does not truncate arbitrary text.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_view_popup;
/// let mut frame = FrameBuffer::new();
/// draw_view_popup(&mut St7789Renderer::new(&mut frame), "TRACK");
/// assert_eq!(
///     frame.as_slice().get(58984..58986),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "view border top left"
/// );
/// ```
#[inline]
pub fn draw_view_popup<D>(
    display: &mut D,
    name: &str,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mid = center(display.bounding_box().size);
    panel(display, mid, Size::new(210, 50), WHITE, RED);
    let Ok(_) = Text::with_text_style(name, translated(mid, 0, 5), TITLE_STYLE_WHITE, CENTERED).draw(display);
}

/// Draws immutable warning `page` into `display`, clipping all text/status/page
/// labels to a centered 216x136 outer panel.
///
/// Uses its palette and captured blink
/// phase; caller retains episode identity until matching transfer completion.
/// Dedicated cylinder pages generate at most four 31-byte ASCII lines in 6x10
/// font from one stored message; drawing does not create live measurement evidence.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::view_state::WarningPage;
/// use dashboard_core::widgets::draw_warning_page;
/// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), true);
/// let mut frame = FrameBuffer::new();
/// draw_warning_page(&mut St7789Renderer::new(&mut frame), page);
/// assert!(
///     frame.iter().any(|byte| *byte != 0),
///     "visible warning text or border"
/// );
/// ```
#[inline]
pub fn draw_warning_page<D, const ROWS: usize>(
    display: &mut D,
    page: WarningPage<ROWS>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mid = center(display.bounding_box().size);
    let foreground = panel_color(page.colors().foreground);
    let background = panel_color(page.colors().background);
    let (ink, fill) = if page.blink() {
        (foreground, background)
    } else {
        (background, foreground)
    };
    let text = MonoTextStyle::new(&FONT_10X20, ink);
    let outer = Rectangle::new(translated(mid, -108, -68), Size::new(216, 136));
    let mut clipped = display.clipped(&outer);
    panel(&mut clipped, mid, Size::new(210, 130), ink, fill);

    let Ok(_) = Text::with_text_style("WARNING", translated(mid, 0, -40), text, CENTERED).draw(&mut clipped);
    if page.cylinder_mask() != 0 {
        let compact = MonoTextStyle::new(&FONT_6X10, ink);
        let mut baseline = -18_i32;
        for (cylinder, prefix) in
            Cylinder::ALL
                .into_iter()
                .zip(["Cylinder 1 ", "Cylinder 2 ", "Cylinder 3 ", "Cylinder 4 "])
        {
            if page.cylinder_mask() & (1_u8 << cylinder.index()) == 0 {
                continue;
            }
            let mut line = heapless::String::<31>::new();
            if page
                .lines()
                .first()
                .is_none_or(|message| write!(line, "{prefix}{}", message.as_str()).is_err())
            {
                line = cell_text::label("INVALID");
            }
            let Ok(_) =
                Text::with_text_style(&line, translated(mid, 0, baseline), compact, CENTERED).draw(&mut clipped);
            baseline = baseline.strict_add(18);
        }
        let Ok(_) = Text::with_text_style(
            page.status(0),
            translated(mid, 0, 48),
            MonoTextStyle::new(&FONT_4X6, ink),
            CENTERED,
        )
        .draw(&mut clipped);
    } else {
        for (page_row, line) in (0_u8..).zip(page.lines()) {
            let baseline = i32::from(page_row).strict_mul(28).strict_sub(24);
            let Ok(_) =
                Text::with_text_style(line.as_str(), translated(mid, 0, baseline), text, CENTERED).draw(&mut clipped);
            let small = MonoTextStyle::new(LABEL_FONT, ink);
            let Ok(_) = Text::with_text_style(
                page.status(usize::from(page_row)),
                translated(mid, 0, baseline.strict_add(11)),
                small,
                CENTERED,
            )
            .draw(&mut clipped);
        }
    }
    let mut page_text: heapless::String<8> = heapless::String::new();
    if write!(page_text, "{}/{}", page.number(), page.total()).is_err() {
        page_text = cell_text::label("--");
    }
    let small = MonoTextStyle::new(LABEL_FONT, ink);
    let Ok(_) = Text::with_text_style(&page_text, translated(mid, 0, 59), small, CENTERED).draw(&mut clipped);
}
