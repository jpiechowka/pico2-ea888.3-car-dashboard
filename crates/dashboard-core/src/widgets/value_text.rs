//! Allocation-free integer enlargement of the existing bitmap value fonts.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::widgets::value_text::fit_value;
//! use embedded_graphics::geometry::Size;
//! assert!(
//!     fit_value("123", Size::new(13, 8), 1).is_none(),
//!     "one pixel too narrow"
//! );
//! assert!(
//!     fit_value("123", Size::new(14, 8), 1).is_some(),
//!     "exact outlined fit"
//! );
//! ```
use core::convert::Infallible;

use embedded_graphics::mono_font::ascii::{FONT_4X6, FONT_10X20};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::{Baseline, Text, TextStyleBuilder};

use super::primitives::{ValueOutline, outline_color_for_text, panel_bounds, translated};
use crate::ui::{LABEL_FONT, VALUE_FONT, VALUE_FONT_MEDIUM};

#[derive(Clone, Copy, Debug)]
/// Complete ASCII value layout including integer enlargement and physical outline margin.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::value_text::{ValueFont, fit_value};
/// use embedded_graphics::geometry::Size;
/// let layout = fit_value("10", Size::new(10, 8), 1);
/// assert_eq!(
///     layout.map(
///         |ValueFont {
///              size,
///              scale: _,
///              font: _,
///          }| size
///     ),
///     Some(Size::new(10, 8)),
///     "two digits and outline"
/// );
/// ```
pub struct ValueFont {
    /// Selected immutable bitmap font, borrowed from the shared fixed font catalogue.
    pub font: &'static MonoFont<'static>,
    /// Integer glyph enlargement in `1..=3`; outline thickness is independent.
    pub scale: u32,
    /// Includes one physical pixel of outline on each side.
    pub size: Size,
}

/// Only bounded single-line ASCII values are supported. Return no layout when
/// even the smallest complete string cannot fit. Never use clipping to fit it.
///
/// Returns the tallest layout for `text` inside pixel `bounds`, considering
/// enlargement up to `max_scale` capped at three, retaining first-candidate ties.
/// Empty/nonprintable/non-ASCII/>16-byte text, zero scale or insufficient space returns `None`.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::value_text::fit_value;
/// use embedded_graphics::geometry::Size;
/// assert!(
///     fit_value("100", Size::new(14, 8), 1).is_some(),
///     "exact three digit fit"
/// );
/// assert!(
///     fit_value("100", Size::new(14, 8), 0).is_none(),
///     "zero scale rejected"
/// );
/// ```
#[inline]
#[must_use = "use the fitted font and dimensions"]
pub fn fit_value(
    text: &str,
    bounds: Size,
    max_scale: u32,
) -> Option<ValueFont> {
    if text.is_empty() || text.len() > 16 || !text.bytes().all(|byte| (32..=126).contains(&byte)) {
        return None;
    }
    let count = u32::try_from(text.len()).ok()?;
    let mut best: Option<ValueFont> = None;
    for scale in 1..=max_scale.min(3) {
        for font in [VALUE_FONT, VALUE_FONT_MEDIUM, &FONT_10X20, LABEL_FONT, &FONT_4X6] {
            let advance = font.character_size.width.strict_add(font.character_spacing);
            let width = count
                .strict_mul(advance)
                .strict_sub(font.character_spacing)
                .strict_mul(scale)
                .strict_add(2);
            let height = font.character_size.height.strict_mul(scale).strict_add(2);
            if width <= bounds.width && height <= bounds.height && best.is_none_or(|old| height > old.size.height) {
                best = Some(ValueFont {
                    font,
                    scale,
                    size: Size::new(width, height),
                });
            }
        }
    }
    best
}

/// Draw the already-fitted string inside its independent lane. The outline is
/// always one panel pixel, even when the glyphs are enlarged two or three times.
///
/// Fits `text` within `lane` using `max_scale` capped at three, then draws in
/// `color` into `display`, horizontally centered and one pixel below the lane top.
/// Returns occupied height including outline, or zero for invalid/unfittable inputs.
/// Coordinates must lie in `-320..=320` and dimensions at most 320 or drawing is inert.
/// Raster writes are infallible; returned height is layout evidence, not transfer success.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::value_text::draw_fitted_value;
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let mut frame = FrameBuffer::new();
/// let mut target = St7789Renderer::new(&mut frame);
/// let lane = Rectangle::new(Point::zero(), Size::new(10, 8));
/// assert_eq!(
///     draw_fitted_value(&mut target, "10", lane, 1, Rgb565::WHITE),
///     8,
///     "height includes the outline"
/// );
/// assert_eq!(
///     draw_fitted_value(&mut target, "100", lane, 1, Rgb565::WHITE),
///     0,
///     "oversized text is inert"
/// );
/// ```
#[inline]
pub fn draw_fitted_value<D>(
    display: &mut D,
    text: &str,
    lane: Rectangle,
    max_scale: u32,
    color: Rgb565,
) -> u32
where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    ValueRun::new(text, ValueOutline::default()).draw(display, lane, max_scale, color)
}

/// Paint `text` in `color` onto `display` when a whole value fits `lane` up to
/// `max_scale`. Fixed lanes never use a returned height to shift the next row.
///
/// Short values in wide gauges admit larger whole digits. See
/// [`wide_compact_gauges_give_short_values_larger_complete_digits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
pub(crate) fn draw_fixed_value<D>(
    display: &mut D,
    text: &str,
    lane: Rectangle,
    max_scale: u32,
    color: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if let Some(value) = fitted_lane(text, lane, max_scale) {
        paint_value(display, text, lane, value, color, ValueOutline::default());
    }
}

/// One complete primary text lane with the scene's selected physical outline.
#[derive(Clone, Copy)]
pub(crate) struct ValueRun<'text> {
    /// Full text, validated before drawing without truncation.
    text: &'text str,
    /// Selected offsets. Both modes reserve one panel pixel at each edge.
    outline: ValueOutline,
}

impl<'text> ValueRun<'text> {
    /// Returns a borrowed primary `text` run with the selected `outline`.
    pub(crate) const fn new(
        text: &'text str,
        outline: ValueOutline,
    ) -> Self {
        Self { text, outline }
    }

    /// Fits once in pixel `lane` with integer `max_scale` capped at three and paints into
    /// `display` in `color`. Returns occupied height including outline, or zero when rejected.
    pub(crate) fn draw<D>(
        self,
        display: &mut D,
        lane: Rectangle,
        max_scale: u32,
        color: Rgb565,
    ) -> u32
    where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Some(value) = fitted_lane(self.text, lane, max_scale) else {
            return 0;
        };
        paint_value(display, self.text, lane, value, color, self.outline);
        value.size.height
    }

    /// Paints the complete number into `display` in `color`, or a complete FIT! if it fails.
    /// The fixed pixel `lane` and integer `max_scale` (capped at three) also bound the fallback.
    /// If neither fits, or the lane is outside panel arithmetic limits, draws nothing.
    pub(crate) fn draw_or_error<D>(
        self,
        display: &mut D,
        lane: Rectangle,
        max_scale: u32,
        color: Rgb565,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if self.draw(display, lane, max_scale, color) == 0
            && let Some(value) = fitted_lane("FIT!", lane, max_scale)
        {
            paint_value(display, "FIT!", lane, value, color, self.outline);
        }
    }
}

/// Return a complete layout for `text` in `lane` up to `max_scale`, or `None` for invalid panel bounds.
///
/// Oversized lanes produce no layout. See
/// [`unrepresentable_or_nonpanel_lanes_cannot_overflow_coordinate_arithmetic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
fn fitted_lane(
    text: &str,
    lane: Rectangle,
    max_scale: u32,
) -> Option<ValueFont> {
    // A lane cannot exceed this dashboard's panel. Bound arbitrary public API
    // coordinates before Rectangle/Point arithmetic, including signed overflow.
    if !panel_bounds(lane) {
        return None;
    }
    fit_value(text, lane.size, max_scale)
}

/// Paint the pre-fitted `value` layout for `text` inside `lane` on `display` using `color`
/// and the same physical `outline` offsets for compact and enlarged glyphs.
///
/// The 156 by 64 lane fits 1.7 with a one-pixel outline. See
/// [`enlarged_glyphs_match_independent_expansion_and_one_pixel_outline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
fn paint_value<D>(
    display: &mut D,
    text: &str,
    lane: Rectangle,
    value: ValueFont,
    color: Rgb565,
    outline: ValueOutline,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let position = translated(
        lane.top_left,
        lane.size
            .width
            .strict_sub(value.size.width)
            .strict_div(2)
            .strict_add(1)
            .cast_signed(),
        1,
    );
    let source = Size::new(
        value.size.width.strict_sub(2).strict_div(value.scale),
        value.font.character_size.height,
    );
    let style = TextStyleBuilder::new().baseline(Baseline::Top).build();
    if value.scale == 1 {
        // Fitting proves the complete unscaled glyph + outline stays in its
        // lane. Keep the existing widget/panel clipping, without adding another
        // per-pixel adapter to the compact hot path.
        outline.draw(display, text, position, value.font, color, style);
        return;
    }
    let mut clipped = display.clipped(&lane);
    for &(dx, dy) in outline.offsets() {
        let mut target = Enlarged {
            display: &mut clipped,
            position: translated(position, dx, dy),
            scale: value.scale,
            source,
        };
        let Ok(_) = Text::with_text_style(
            text,
            Point::zero(),
            MonoTextStyle::new(value.font, outline_color_for_text(color)),
            style,
        )
        .draw(&mut target);
    }
    let mut target = Enlarged {
        display: &mut clipped,
        position,
        scale: value.scale,
        source,
    };
    let Ok(_) =
        Text::with_text_style(text, Point::zero(), MonoTextStyle::new(value.font, color), style).draw(&mut target);
}

/// Synchronous glyph-pixel adapter coalescing same-color horizontal runs into scaled rectangles.
struct Enlarged<'target, D> {
    /// Caller-owned target, clipped to the value lane before constructing this adapter.
    display: &'target mut D,
    /// Target-pixel origin for source `(0, 0)`, including any physical outline offset.
    position: Point,
    /// Bounded integer enlargement factor, established by the fitter.
    scale: u32,
    /// Unscaled glyph-run bounds used to reject pixels outside the source lane.
    source: Size,
}

impl<D> OriginDimensions for Enlarged<'_, D> {
    /// Returns the unscaled source glyph-run dimensions.
    ///
    /// An enlarged 82C uses the original glyph dimensions as source bounds. See
    /// [`enlarged_glyphs_match_independent_expansion_and_one_pixel_outline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
    fn size(&self) -> Size { self.source }
}

impl<D> DrawTarget for Enlarged<'_, D>
where
    D: DrawTarget<Color = Rgb565>,
{
    /// RGB565 source and destination color format.
    type Color = Rgb565;
    /// Underlying target error, propagated after any already drawn runs.
    type Error = D::Error;

    /// Draws bounded source `pixels`, merging adjacent same-color pixels on a
    /// scanline. Returns the first target error or success; out-of-bounds source
    /// pixels are skipped and earlier rectangles remain drawn on failure.
    ///
    /// An enlarged 82C keeps a one-pixel outline. See
    /// [`enlarged_glyphs_match_independent_expansion_and_one_pixel_outline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
    fn draw_iter<I>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        // Join adjacent pixels in a glyph scanline into one rectangle. This keeps
        // enlargement cheap on the framebuffer without a scratch bitmap.
        let mut run: Option<(Point, Rgb565, u32)> = None;
        for Pixel(point, color) in pixels {
            if !self.bounding_box().contains(point) {
                continue;
            }
            if let Some((start, previous, length)) = run {
                if color == previous && point.y == start.y && point.x == start.x.strict_add(length.cast_signed()) {
                    run = Some((start, previous, length.strict_add(1)));
                    continue;
                }
                self.flush(start, previous, length)?;
            }
            run = Some((point, color, 1));
        }
        if let Some((start, color, length)) = run {
            self.flush(start, color, length)?;
        }
        Ok(())
    }
}

impl<D> Enlarged<'_, D>
where
    D: DrawTarget<Color = Rgb565>,
{
    /// Writes the fitted run beginning at source `start`, containing `length`
    /// pixels of `color`, as one scaled rectangle. Returns the underlying target
    /// result; caller-established source/scale bounds keep arithmetic within panel limits.
    ///
    /// # Errors
    /// Return the first failed rectangle fill. Earlier runs remain painted.
    ///
    /// Scaling the 82C runs preserves the independent glyph mask. See
    /// [`enlarged_glyphs_match_independent_expansion_and_one_pixel_outline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/value_text.rs).
    fn flush(
        &mut self,
        start: Point,
        color: Rgb565,
        length: u32,
    ) -> Result<(), D::Error> {
        self.display.fill_solid(
            &Rectangle::new(
                translated(
                    self.position,
                    start.x.strict_mul(self.scale.cast_signed()),
                    start.y.strict_mul(self.scale.cast_signed()),
                ),
                Size::new(length.strict_mul(self.scale), self.scale),
            ),
            color,
        )
    }
}
