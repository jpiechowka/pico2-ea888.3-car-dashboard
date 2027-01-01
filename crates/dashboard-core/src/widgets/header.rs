//! Native landscape/portrait headers and default-grid divider geometry.
use core::convert::Infallible;

use dashboard_config::Geometry;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;

use crate::config::{COL_WIDTH, HEADER_HEIGHT, ROW_HEIGHT, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::configured_scene::target_geometry;
use crate::redraw::{FpsMode, FpsText, format_fps};
use crate::samples::DataMode;
use crate::ui::{CENTERED, GRAY, LABEL_STYLE_WHITE, LEFT_ALIGNED, RED, RIGHT_ALIGNED, TITLE_STYLE_WHITE, WHITE};
use crate::vehicle_status::VehicleStatus;

/// Landscape title center/baseline in pixels.
const HEADER_TITLE_POS: Point = Point::new(160, 19);
/// Landscape FPS right edge/baseline, five pixels inside the panel.
const HEADER_FPS_POS: Point = Point::new((SCREEN_WIDTH - 5).cast_signed(), 17);
/// Landscape header top-left at the framebuffer origin.
const HEADER_RECT_POS: Point = Point::new(0, 0);
/// Landscape header dimensions, 320 by 26 pixels.
const HEADER_RECT_SIZE: Size = Size::new(SCREEN_WIDTH, 26);

/// First landscape column divider's top endpoint below the header.
const DIV_V1_START: Point = Point::new(COL_WIDTH.cast_signed(), HEADER_HEIGHT.cast_signed());
/// First landscape column divider's bottom inclusive endpoint.
const DIV_V1_END: Point = Point::new(COL_WIDTH.cast_signed(), (SCREEN_HEIGHT - 1).cast_signed());
/// Middle landscape column divider's top endpoint below the header.
const DIV_V2_START: Point = Point::new((COL_WIDTH * 2).cast_signed(), HEADER_HEIGHT.cast_signed());
/// Middle landscape column divider's bottom inclusive endpoint.
const DIV_V2_END: Point = Point::new((COL_WIDTH * 2).cast_signed(), (SCREEN_HEIGHT - 1).cast_signed());
/// Third landscape column divider's top endpoint below the header.
const DIV_V3_START: Point = Point::new((COL_WIDTH * 3).cast_signed(), HEADER_HEIGHT.cast_signed());
/// Third landscape column divider's bottom inclusive endpoint.
const DIV_V3_END: Point = Point::new((COL_WIDTH * 3).cast_signed(), (SCREEN_HEIGHT - 1).cast_signed());
/// Landscape row divider's left endpoint at y=133 pixels.
const DIV_H_START: Point = Point::new(0, (HEADER_HEIGHT + ROW_HEIGHT).cast_signed());
/// Landscape row divider's right inclusive endpoint.
const DIV_H_END: Point = Point::new(
    (SCREEN_WIDTH - 1).cast_signed(),
    (HEADER_HEIGHT + ROW_HEIGHT).cast_signed(),
);

/// One-pixel gray divider stroke.
const DIVIDER_STYLE: PrimitiveStyle<Rgb565> = PrimitiveStyle::with_stroke(GRAY, 1);
/// Opaque red header fill, clearing previous status/FPS text.
const HEADER_FILL_STYLE: PrimitiveStyle<Rgb565> = PrimitiveStyle::with_fill(RED);

/// Draws the synthetic Demo header into `display` using `fps_mode`, instantaneous
/// `fps_instant` and window-average `fps_average` completed transfers/second.
///
/// Invalid rates become unavailable labels; the pixel target is infallible.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::widgets::draw_header;
/// let mut frame = FrameBuffer::new();
/// draw_header(
///     &mut St7789Renderer::new(&mut frame),
///     FpsMode::Combined,
///     60.0,
///     59.9,
/// );
/// assert_eq!(
///     frame.as_slice().get(0..2),
///     Some([0xF8_u8, 0].as_slice()),
///     "red origin"
/// );
/// ```
#[inline]
pub fn draw_header<D>(
    display: &mut D,
    fps_mode: FpsMode,
    fps_instant: f32,
    fps_average: f32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_mode_header(display, DataMode::Demo, fps_mode, fps_instant, fps_average);
}

/// Draws `mode` into `display` with an empty Demo status label, selecting FPS text
/// via `fps_mode`, `fps_instant` and `fps_average` transfers/second.
///
/// This compatibility
/// route does not derive vehicle status; the pixel target is infallible.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::samples::DataMode;
/// use dashboard_core::widgets::draw_mode_header;
/// let mut frame = FrameBuffer::new();
/// draw_mode_header(
///     &mut St7789Renderer::new(&mut frame),
///     DataMode::Vehicle,
///     FpsMode::Combined,
///     f32::NAN,
///     f32::NAN,
/// );
/// assert_eq!(
///     frame.as_slice().get(16638..16640),
///     Some([0xF8_u8, 0].as_slice()),
///     "last pixel of header"
/// );
/// ```
#[inline]
pub fn draw_mode_header<D>(
    display: &mut D,
    mode: DataMode,
    fps_mode: FpsMode,
    fps_instant: f32,
    fps_average: f32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_status_header(display, mode, VehicleStatus::Demo, fps_mode, fps_instant, fps_average);
}

/// Clears/draws the 26-pixel header into native-geometry `display` with source
/// `mode`, already classified `status` and `fps_mode` applied to `fps_instant`/
/// `fps_average` completed transfers/second.
///
/// Exact 240x320 uses compact portrait
/// rows; other targets use landscape coordinates. Raster writes are infallible; rates do not prove scanout.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::samples::DataMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use dashboard_core::widgets::draw_status_header;
/// let mut frame = FrameBuffer::new();
/// draw_status_header(
///     &mut St7789Renderer::new(&mut frame),
///     DataMode::Demo,
///     VehicleStatus::Demo,
///     FpsMode::Combined,
///     30.0,
///     30.0,
/// );
/// assert_eq!(
///     frame.as_slice().get(16000..16002),
///     Some([0xF8_u8, 0].as_slice()),
///     "last header row"
/// );
/// ```
#[inline]
pub fn draw_status_header<D>(
    display: &mut D,
    mode: DataMode,
    status: VehicleStatus,
    fps_mode: FpsMode,
    fps_instant: f32,
    fps_average: f32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let fps = format_fps(fps_mode, fps_instant, fps_average);
    draw_formatted_status_header(display, mode, status, &fps);
}

/// Paints the fixed-grid header on `display` with source `mode`, captured `status`
/// and the exact preformatted `fps` label. An empty label hides the rate.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::{FpsMode, format_fps};
/// use dashboard_core::samples::DataMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use dashboard_core::widgets::draw_formatted_status_header;
/// let mut frame = FrameBuffer::new();
/// let fps = format_fps(FpsMode::Average, f32::NAN, 42.);
/// draw_formatted_status_header(
///     &mut St7789Renderer::new(&mut frame),
///     DataMode::Demo,
///     VehicleStatus::Demo,
///     &fps,
/// );
/// assert_eq!(frame.first_chunk::<2>(), Some(&[248, 0]), "red header");
/// ```
#[inline]
pub fn draw_formatted_status_header<D>(
    display: &mut D,
    mode: DataMode,
    status: VehicleStatus,
    fps: &FpsText,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if target_geometry(display) == Geometry::Portrait {
        let Ok(()) = display.fill_solid(&Rectangle::new(Point::zero(), Size::new(240, 26)), RED);
        let tiny = MonoTextStyle::new(&FONT_4X6, WHITE);
        let Ok(_) = Text::new(status.label(), Point::new(4, 7), tiny).draw(display);
        let Ok(_) = Text::with_text_style(fps, Point::new(235, 7), tiny, RIGHT_ALIGNED).draw(display);
        let Ok(_) = Text::with_text_style(
            if mode == DataMode::Demo { "DEMO" } else { "VEHICLE" },
            Point::new(120, 22),
            LABEL_STYLE_WHITE,
            CENTERED,
        )
        .draw(display);
        return;
    }
    let Ok(()) = Rectangle::new(HEADER_RECT_POS, HEADER_RECT_SIZE)
        .into_styled(HEADER_FILL_STYLE)
        .draw(display);

    let title = match mode {
        DataMode::Vehicle => "VEHICLE",
        DataMode::Demo => "DEMO",
    };
    let Ok(_) = Text::with_text_style(title, HEADER_TITLE_POS, TITLE_STYLE_WHITE, CENTERED).draw(display);
    let Ok(_) = Text::with_text_style(status.label(), Point::new(4, 17), LABEL_STYLE_WHITE, LEFT_ALIGNED).draw(display);

    if !fps.is_empty() {
        let Ok(_) = Text::with_text_style(fps, HEADER_FPS_POS, LABEL_STYLE_WHITE, RIGHT_ALIGNED).draw(display);
    }
}

/// Draws default-grid divider lines into `display`: 2x4 for exact 240x320, otherwise
/// landscape 4x2. Does not clear cells or account for merged configured widgets;
/// the pixel target is infallible.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::draw_dividers;
/// let mut frame = FrameBuffer::new();
/// draw_dividers(&mut St7789Renderer::new(&mut frame));
/// assert_eq!(
///     frame.as_slice().get(153_440..153_442),
///     Some([0x42_u8, 0x08].as_slice()),
///     "third divider reaches the bottom"
/// );
/// ```
#[inline]
pub fn draw_dividers<D>(display: &mut D)
where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if target_geometry(display) == Geometry::Portrait {
        let Ok(()) = Line::new(Point::new(120, 26), Point::new(120, 319))
            .into_styled(DIVIDER_STYLE)
            .draw(display);
        for row in [99_i32, 173_i32, 246_i32] {
            let Ok(()) = Line::new(Point::new(0, row), Point::new(239, row))
                .into_styled(DIVIDER_STYLE)
                .draw(display);
        }
        return;
    }
    let Ok(()) = Line::new(DIV_V1_START, DIV_V1_END)
        .into_styled(DIVIDER_STYLE)
        .draw(display);

    let Ok(()) = Line::new(DIV_V2_START, DIV_V2_END)
        .into_styled(DIVIDER_STYLE)
        .draw(display);

    let Ok(()) = Line::new(DIV_V3_START, DIV_V3_END)
        .into_styled(DIVIDER_STYLE)
        .draw(display);

    let Ok(()) = Line::new(DIV_H_START, DIV_H_END)
        .into_styled(DIVIDER_STYLE)
        .draw(display);
}
