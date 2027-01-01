//! Shared synchronous drawing; the pixel target is infallible and transfer ownership remains external.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::widgets::primitives::draw_cell_background;
//! use embedded_graphics::mock_display::MockDisplay;
//! use embedded_graphics::pixelcolor::Rgb565;
//! use embedded_graphics::prelude::RgbColor as _;
//! let mut target = MockDisplay::new();
//! draw_cell_background(&mut target, 0, 0, 3, 7, Rgb565::WHITE);
//! assert!(
//!     target.affected_area().is_zero_sized(),
//!     "too narrow for inset"
//! );
//! ```
use core::convert::Infallible;
use core::fmt::Write as _;

use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Text, TextStyle};
use num_traits::ToPrimitive as _;

use super::cell_text;
use crate::history::{BUCKETS, HistoryView};
use crate::ui::CENTERED;
use crate::ui::colors::readable_foreground;

/// Fills `display` with `bg_color` inside a two-pixel inset of pixel `left`, `top`,
/// width `width`, height `height`; dimensions below four are inert.
///
/// Origins and dimensions above 320 are inert. No cell clip is added.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::primitives::draw_cell_background;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let mut frame = FrameBuffer::new();
/// draw_cell_background(
///     &mut St7789Renderer::new(&mut frame),
///     0,
///     0,
///     8,
///     8,
///     Rgb565::RED,
/// );
/// assert_eq!(
///     frame.as_slice().get(1284..1286),
///     Some([0xF8_u8, 0].as_slice()),
///     "red inset origin"
/// );
/// ```
#[inline]
pub fn draw_cell_background<D>(
    display: &mut D,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    bg_color: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(area) = cell_bounds(left, top, width, height) else {
        return;
    };
    if width < 4 || height < 4 {
        return;
    }
    let inner = Rectangle::new(
        translated(area.top_left, 2, 2),
        Size::new(width.strict_sub(4), height.strict_sub(4)),
    );
    let Ok(()) = display.fill_solid(&inner, bg_color);
}

/// Return an admitted unsigned legacy cell at `left`, `top` with `width` by `height` pixels.
/// Origins and dimensions beyond the panel span return `None` before conversion.
///
/// An unsigned maximum origin is rejected before the inset. See
/// [`background_overflow_is_inert`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/primitives.rs).
pub(super) fn cell_bounds(
    left: u32,
    top: u32,
    width: u32,
    height: u32,
) -> Option<Rectangle> {
    if left > 320 || top > 320 {
        return None;
    }
    let area = Rectangle::new(
        Point::new(left.cast_signed(), top.cast_signed()),
        Size::new(width, height),
    );
    panel_bounds(area).then_some(area)
}

/// Draws a one-pixel `color` arrow on `display` centered at bounded pixel `left`, `top`.
///
/// `rising` points up, otherwise down; footprint extends three pixels horizontally
/// and four vertically. Centers outside `-320..=320` are inert.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::primitives::draw_trend_arrow;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let mut frame = FrameBuffer::new();
/// draw_trend_arrow(
///     &mut St7789Renderer::new(&mut frame),
///     10,
///     10,
///     true,
///     Rgb565::WHITE,
/// );
/// assert_eq!(
///     frame.as_slice().get(3860..3862),
///     Some([0xFF_u8, 0xFF].as_slice()),
///     "rising arrow tip"
/// );
/// ```
#[inline]
pub fn draw_trend_arrow<D>(
    display: &mut D,
    left: i32,
    top: i32,
    rising: bool,
    color: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let center = Point::new(left, top);
    if !panel_bounds(Rectangle::new(center, Size::zero())) {
        return;
    }
    let style = PrimitiveStyle::with_stroke(color, 1);
    let direction = if rising { -1_i32 } else { 1_i32 };
    let tip = translated(center, 0, direction.strict_mul(4));
    for origin in [
        translated(center, 0, direction.strict_mul(-4)),
        translated(center, -3, direction),
        translated(center, 3, direction),
    ] {
        let Ok(()) = Line::new(origin, tip).into_styled(style).draw(display);
    }
}

/// Chronological window in a borrowed ring of raw graph samples.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::primitives::{GraphRing, draw_mini_graph};
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let ring = GraphRing {
///     buffer: &[4.0, 3.0],
///     capacity: 2,
///     start: 1,
///     count: 2,
/// };
/// let mut frame = FrameBuffer::new();
/// let area = Rectangle::new(Point::zero(), Size::new(10, 10));
/// draw_mini_graph(
///     &mut St7789Renderer::new(&mut frame),
///     area,
///     ring,
///     (3.0, 4.0),
///     |_| Rgb565::RED,
/// );
/// assert_eq!(
///     frame.as_slice().get(1294..1296),
///     Some([0xF8_u8, 0].as_slice()),
///     "slot zero wraps to upper right"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct GraphRing<'samples> {
    /// Physical sample storage. Nonfinite values are gaps.
    pub buffer: &'samples [f32],
    /// Number of leading slots in use, at most the length of the buffer.
    pub capacity: usize,
    /// Physical slot of the oldest selected sample, strictly below capacity.
    pub start: usize,
    /// Number of consecutive samples, wrapping at capacity. Zero draws nothing.
    pub count: usize,
}

/// Draws `ring` into pixel rectangle `area` on `display`. Origins outside -320..=320,
/// dimensions outside 5..=320, invalid ring metadata and counts above capacity are inert.
///
/// `range` gives the canonical minimum and maximum. Its span must be finite and
/// nonnegative. Values clamp only for positioning. `color_fn` receives each finite
/// raw value. Callers must bound the linear work by limiting the sample count.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::primitives::{GraphRing, draw_mini_graph};
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let mut frame = FrameBuffer::new();
/// draw_mini_graph(
///     &mut St7789Renderer::new(&mut frame),
///     Rectangle::new(Point::zero(), Size::new(10, 10)),
///     GraphRing {
///         buffer: &[1.0],
///         capacity: 1,
///         start: 0,
///         count: 1,
///     },
///     (0.0, 1.0),
///     |_| Rgb565::RED,
/// );
/// assert_eq!(
///     frame.as_slice().get(1294..1296),
///     Some([0xF8_u8, 0].as_slice()),
///     "one sample reaches the upper right"
/// );
/// ```
#[inline]
pub fn draw_mini_graph<D, F>(
    display: &mut D,
    area: Rectangle,
    ring: GraphRing<'_>,
    range: (f32, f32),
    color_fn: F,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
    F: Fn(f32) -> Rgb565,
{
    let GraphRing {
        buffer,
        capacity,
        start,
        count,
    } = ring;
    let Some(slots) = buffer.get(..capacity) else {
        return;
    };
    if count == 0 || count > capacity || start >= capacity {
        return;
    }
    let (wrapped, current) = slots.split_at(start);
    let samples = current
        .iter()
        .chain(wrapped)
        .take(count)
        .map(|&sample| sample.is_finite().then_some(sample));
    draw_graph_points(display, area, count, range, samples, color_fn);
}

/// The window always occupies sixty positions; absent buckets break connectivity.
///
/// Draws `history` and its seconds label into pixel rectangle `area` on `display`.
/// `bounds` supplies canonical min/max, or `None` draws only
/// duration. `color_fn` receives raw values for segments and zero for the label.
/// Width outside `5..=320`, height outside `12..=320`, or origins
/// outside `-320..=320` are inert; finite bounds are validated by the point renderer.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::widgets::primitives::draw_history_graph;
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let history = snapshot.sensor(SensorId::Oil).history();
/// let mut frame = FrameBuffer::new();
/// draw_history_graph(
///     &mut St7789Renderer::new(&mut frame),
///     Rectangle::new(Point::zero(), Size::new(80, 30)),
///     history,
///     None,
///     |_| Rgb565::RED,
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[0xF8_u8, 0]),
///     "empty history retains the red duration"
/// );
/// ```
#[inline]
pub fn draw_history_graph<D, F>(
    display: &mut D,
    area: Rectangle,
    history: HistoryView<'_>,
    bounds: Option<(f32, f32)>,
    color_fn: F,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
    F: Fn(f32) -> Rgb565,
{
    let origin = area.top_left;
    let Size { width, height } = area.size;
    if width < 5 || height < 12 || !panel_bounds(area) {
        return;
    }
    let anchor = translated(
        origin,
        width.strict_div(2).cast_signed(),
        height.strict_sub(1).cast_signed(),
    );
    let mut label = heapless::String::<8>::new();
    if write!(label, "{}s", history.duration_seconds()).is_err() {
        label = cell_text::label("--");
    }
    let Ok(_) =
        Text::with_text_style(&label, anchor, MonoTextStyle::new(&FONT_4X6, color_fn(0.0)), CENTERED).draw(display);
    if let Some(range) = bounds {
        let plot = Rectangle::new(origin, Size::new(width, height.strict_sub(7)));
        draw_graph_points(display, plot, BUCKETS, range, history.values(), color_fn);
    }
}

/// Draw `count` chronological `samples` in `area` on `display` with a two-pixel inset.
/// Each finite raw value sets its segment color via `color_fn`. Missing points break lines.
///
/// The finite `range` clamps positions only. Equal endpoints center the trace.
/// Invalid or reversed scales and inadmissible dimensions draw nothing. A single
/// sample occupies the rightmost pixel, preserving the newest sample position.
///
/// A nonfinite middle sample disconnects its neighbors. See
/// [`nonfinite_graph_sample_breaks_the_line_without_fabricating_a_point`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/ui_contract.rs).
fn draw_graph_points<D, F>(
    display: &mut D,
    area: Rectangle,
    count: usize,
    range: (f32, f32),
    samples: impl Iterator<Item = Option<f32>>,
    color_fn: F,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
    F: Fn(f32) -> Rgb565,
{
    let (data_min, data_max) = range;
    let data_range = data_max - data_min;
    if !panel_bounds(area) || area.size.width < 5 || area.size.height < 5 || !data_range.is_finite() || data_range < 0.0
    {
        return;
    }
    let Ok(height) = u16::try_from(area.size.height.strict_sub(5)) else {
        return;
    };
    let Ok(width) = usize::try_from(area.size.width.strict_sub(5)) else {
        return;
    };
    let start = translated(area.top_left, 2, 2);
    let max_y = start.y.strict_add(i32::from(height));
    // The distributed remainder puts both endpoints on exact pixel columns
    // without a division per sample, even for more samples than columns.
    let intervals = count.saturating_sub(1).max(1);
    let step = width.strict_div(intervals);
    let remainder = width.strict_rem(intervals);
    let mut error = 0_usize;
    let mut column = if count == 1 { width } else { 0 };
    let mut previous = None;
    for sample in samples {
        let Ok(offset) = i32::try_from(column) else {
            return;
        };
        let screen_x = start.x.strict_add(offset);
        column = column.strict_add(step);
        error = error.strict_add(remainder);
        if error >= intervals {
            error = error.strict_sub(intervals);
            column = column.strict_add(1);
        }
        let Some(value) = sample else {
            previous = None;
            continue;
        };
        let screen_y = if data_range > 0.0 {
            let fraction = (value.clamp(data_min, data_max) - data_min) / data_range;
            let Some(rise) = (fraction * f32::from(height)).to_i32() else {
                previous = None;
                continue;
            };
            max_y.strict_sub(rise.clamp(0_i32, i32::from(height)))
        } else {
            start.y.strict_add(i32::from(height.strict_div(2)))
        };
        let point = Point::new(screen_x, screen_y);
        let line_color = color_fn(value);
        let line_style = PrimitiveStyle::with_stroke(line_color, 1);

        if let Some(start_point) = previous {
            let Ok(()) = Line::new(start_point, point).into_styled(line_style).draw(display);
        } else {
            let Ok(()) = Pixel(point, line_color).draw(display);
        }
        previous = Some(point);
    }
}

#[inline]
/// Returns the shared high-contrast black/white outline choice for `text_color`.
///
/// White glyphs receive black outline pixels. See
/// [`enlarged_glyphs_match_independent_expansion_and_one_pixel_outline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
pub(crate) fn outline_color_for_text(text_color: Rgb565) -> Rgb565 { readable_foreground(text_color) }

#[cfg(any(feature = "simple-outline", feature = "alloc"))]
/// Two one-panel-pixel shadow offsets used by the reduced-cost outline feature.
const SIMPLE: &[(i32, i32)] = &[(1, 1), (1, 0)];
#[cfg(any(not(feature = "simple-outline"), feature = "alloc"))]
/// Eight one-panel-pixel neighbors forming the full outline around each glyph.
const DETAILED: &[(i32, i32)] = &[(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];

/// One frame's glyph outline. Firmware compiles only the selected variant.
/// Studio can choose either at render time without changing configuration bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::primitives::ValueOutline;
/// let outline = ValueOutline::default();
/// assert_eq!(
///     outline,
///     ValueOutline::default(),
///     "build default remains stable"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueOutline {
    /// Two shadow offsets.
    #[cfg(any(feature = "simple-outline", feature = "alloc"))]
    #[cfg_attr(feature = "simple-outline", default)]
    Simple,
    /// All eight adjacent offsets.
    #[cfg(any(not(feature = "simple-outline"), feature = "alloc"))]
    #[cfg_attr(not(feature = "simple-outline"), default)]
    Detailed,
}

/// Draws `text` into `display` at `position` using bitmap `font`, foreground
/// `text_color` and alignment/baseline `text_style`, first drawing contrasting
/// outline offsets.
///
/// Caller must supply a fitting single-line label and panel font. Positions
/// outside `-320..=320` are inert. Caller owns clipping.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::primitives::draw_value_with_outline;
/// use embedded_graphics::geometry::Point;
/// use embedded_graphics::mono_font::ascii::FONT_4X6;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::text::TextStyle;
/// let mut frame = FrameBuffer::new();
/// draw_value_with_outline(
///     &mut St7789Renderer::new(&mut frame),
///     "5",
///     Point::new(30, 30),
///     &FONT_4X6,
///     Rgb565::WHITE,
///     TextStyle::default(),
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[255_u8, 255_u8]),
///     "white foreground remains visible"
/// );
/// ```
#[inline]
pub fn draw_value_with_outline<D>(
    display: &mut D,
    text: &str,
    position: Point,
    font: &MonoFont<'_>,
    text_color: Rgb565,
    text_style: TextStyle,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    ValueOutline::default().draw(display, text, position, font, text_color, text_style);
}

impl ValueOutline {
    /// Return the ordered panel-pixel offsets for this render selection.
    pub(crate) const fn offsets(self) -> &'static [(i32, i32)] {
        match self {
            #[cfg(any(feature = "simple-outline", feature = "alloc"))]
            Self::Simple => SIMPLE,
            #[cfg(any(not(feature = "simple-outline"), feature = "alloc"))]
            Self::Detailed => DETAILED,
        }
    }

    /// Paint fitted `text` and its outline on clipped `display` at panel `position`.
    /// Uses bitmap `font`, foreground `text_color` and `text_style` alignment.
    /// Out-of-panel arithmetic is rejected before applying any offsets.
    #[inline]
    pub(crate) fn draw<D>(
        self,
        display: &mut D,
        text: &str,
        position: Point,
        font: &MonoFont<'_>,
        text_color: Rgb565,
        text_style: TextStyle,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if !panel_bounds(Rectangle::new(position, Size::zero())) {
            return;
        }
        let outline_color = outline_color_for_text(text_color);
        let outline_char_style = MonoTextStyle::new(font, outline_color);
        let main_char_style = MonoTextStyle::new(font, text_color);

        for &(dx, dy) in self.offsets() {
            let offset_pos = translated(position, dx, dy);
            let Ok(_) = Text::with_text_style(text, offset_pos, outline_char_style, text_style).draw(display);
        }

        let Ok(_) = Text::with_text_style(text, position, main_char_style, text_style).draw(display);
    }
}

/// Return `origin` translated by signed pixel offsets `dx` and `dy`.
/// Coordinate admission at each widget keeps both sums within two panel spans.
///
/// The two-pixel inset keeps the newest sample inside the right edge. See
/// [`single_graph_sample_is_visible_at_the_newest_edge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/ui_contract.rs).
pub(super) const fn translated(
    origin: Point,
    dx: i32,
    dy: i32,
) -> Point {
    Point::new(origin.x.strict_add(dx), origin.y.strict_add(dy))
}

/// Return whether `bounds` fits the bounded dashboard workload, allowing
/// negative origins for partially clipped cells. Each axis is at most 320 pixels.
///
/// Extreme signed centers draw no arrow. See
/// [`arrow_overflow_is_inert`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/primitives.rs).
pub(super) fn panel_bounds(bounds: Rectangle) -> bool {
    (-320_i32..=320_i32).contains(&bounds.top_left.x)
        && (-320_i32..=320_i32).contains(&bounds.top_left.y)
        && bounds.size.width <= 320
        && bounds.size.height <= 320
}

#[cfg(test)]
/// Out-of-range positions must not wrap into the visible display.
mod tests {
    use embedded_graphics::mock_display::MockDisplay;
    use embedded_graphics::mono_font::ascii::FONT_4X6;

    use super::{Point, Rgb565, RgbColor as _, draw_cell_background, draw_trend_arrow, draw_value_with_outline};
    use crate::ui::CENTERED;

    /// # Panics
    /// Panics if a malformed cell wraps its two-pixel inset onto the panel.
    #[test]
    fn background_overflow_is_inert() {
        let mut target = MockDisplay::new();
        draw_cell_background(&mut target, u32::MAX, 0, 10, 10, Rgb565::RED);
        assert!(target.affected_area().is_zero_sized(), "wrapped background");
    }

    /// # Panics
    /// Panics if an extreme center overflows while drawing either arrowhead.
    #[test]
    fn arrow_overflow_is_inert() {
        let mut target = MockDisplay::new();
        draw_trend_arrow(&mut target, i32::MAX, i32::MIN, true, Rgb565::RED);
        draw_trend_arrow(&mut target, i32::MIN, i32::MAX, false, Rgb565::RED);
        assert!(target.affected_area().is_zero_sized(), "wrapped arrow");
    }

    /// # Panics
    /// Panics if an offset beyond the coordinate limit wraps an outline.
    #[test]
    fn outline_overflow_is_inert() {
        let mut target = MockDisplay::new();
        draw_value_with_outline(
            &mut target,
            "0",
            Point::new(i32::MAX, 0),
            &FONT_4X6,
            Rgb565::RED,
            CENTERED,
        );
        assert!(target.affected_area().is_zero_sized(), "wrapped glyph");
    }
}
