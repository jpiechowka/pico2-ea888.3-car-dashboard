//! Operation counts at the physical RGB565 drawing boundary.
use core::convert::Infallible;

use dashboard_host_validation::display::St7789Renderer;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// Software surface recording filled rectangles separately from glyph and line pixels.
pub(crate) struct PaintLog<'frame> {
    /// Production framebuffer writer with native row stride.
    target: St7789Renderer<'frame>,
    /// Ordered fill area and RGB565 ink after caller clipping.
    fills: Vec<(Rectangle, Rgb565)>,
    /// Iterator calls, including one per line in the pinned graphics implementation.
    batches: usize,
}

impl<'frame> PaintLog<'frame> {
    /// Returns an empty log forwarding every paint to the supplied `target`.
    pub(crate) const fn new(target: St7789Renderer<'frame>) -> Self {
        Self {
            target,
            fills: Vec::new(),
            batches: 0,
        }
    }

    /// Returns all solid rectangles in drawing order, including overdraw.
    pub(crate) fn fills(&self) -> &[(Rectangle, Rgb565)] { &self.fills }

    /// Returns iterator calls and total solid pixel stores, including overdraw.
    pub(crate) fn work(&self) -> (usize, u32) {
        let stores = self
            .fills
            .iter()
            .map(|fill| fill.0.size.width.strict_mul(fill.0.size.height))
            .sum();
        (self.batches, stores)
    }
}

impl OriginDimensions for PaintLog<'_> {
    /// Returns the underlying panel size in pixels.
    fn size(&self) -> Size { self.target.size() }
}

impl DrawTarget for PaintLog<'_> {
    /// Lossless panel colour.
    type Color = Rgb565;
    /// No transport occurs during rasterization.
    type Error = Infallible;

    /// Forwards glyph and line `pixels` in order. Returns success after the infallible draw.
    fn draw_iter<I>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        self.batches = self.batches.strict_add(1);
        self.target.draw_iter(pixels)
    }

    /// Records the rectangle `area` before painting `color`. Returns success after the infallible fill.
    fn fill_solid(
        &mut self,
        area: &Rectangle,
        color: Rgb565,
    ) -> Result<(), Self::Error> {
        self.fills.push((*area, color));
        self.target.fill_solid(area, color)
    }
}
