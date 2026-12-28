//! Fixed-size RGB565 storage and hardware-independent drawing.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::display::{FrameBuffer, St7789Renderer};
//! use embedded_graphics::pixelcolor::{Rgb565, RgbColor as _};
//!
//! let mut frame = FrameBuffer::new();
//! St7789Renderer::new(&mut frame).clear_buffer(Rgb565::RED);
//! assert_eq!(
//!     frame.first_chunk::<2>(),
//!     Some(&[0xF8, 0x00]),
//!     "red in panel order"
//! );
//! ```
use core::convert::Infallible;
use core::fmt::{self, Debug, Formatter};
use core::ops::{Deref, DerefMut};

use dashboard_config::Geometry;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// Landscape width in pixels; portrait swaps the logical axes.
pub const WIDTH: usize = 320;
/// Landscape height in pixels; both geometries contain 76,800 pixels.
pub const HEIGHT: usize = 240;
/// Complete RGB565 allocation size, 153,600 bytes in either orientation.
pub const FRAME_BYTES: usize = WIDTH * HEIGHT * 2;

/// A framebuffer always has the complete panel size and four-byte alignment.
/// Mutation requires an exclusive borrow. It is intentionally neither Copy nor Clone.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::FrameBuffer;
///
/// let frame = FrameBuffer::new();
/// assert_eq!(frame.len(), 153_600, "full RGB565 frame");
/// assert_eq!(frame.as_ptr().align_offset(4), 0, "word aligned");
/// ```
#[repr(align(4))]
#[derive(PartialEq, Eq)]
pub struct FrameBuffer(
    /// Row-major RGB565 bytes, most significant byte first per pixel.
    [u8; FRAME_BYTES],
);

/// Black pattern evaluated in the firmware's two static initializers.
///
/// A runtime constructor on an unoptimized host may also emit a read-only
/// copy source. Never construct a full local frame on a device task stack.
const BLACK: &[u8; FRAME_BYTES] = &[0; FRAME_BYTES];
impl FrameBuffer {
    /// Returns a full black frame. Firmware uses a static initializer to avoid
    /// placing a 153,600-byte local on a task stack. Examples run on the host.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    ///
    /// let frame = FrameBuffer::new();
    /// assert!(frame.iter().all(|&byte| byte == 0), "black at startup");
    /// ```
    #[inline]
    #[must_use = "the caller owns the initialized frame"]
    pub const fn new() -> Self { const { Self(*BLACK) } }
}

impl Default for FrameBuffer {
    /// Returns zeroed pixel storage, equivalent to [`Self::new`].
    ///
    /// A fresh default frame starts black.
    /// See [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl Deref for FrameBuffer {
    /// Fixed-size wire-order byte array, without geometry metadata.
    type Target = [u8; FRAME_BYTES];

    /// Returns shared access to all panel bytes.
    ///
    /// The first two bytes encode one blue pixel after clearing.
    /// See [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn deref(&self) -> &Self::Target { &self.0 }
}

impl DerefMut for FrameBuffer {
    /// Returns exclusive access to all bytes; callers preserve RGB565/geometry meaning.
    ///
    /// Mutating the first byte leaves its low byte unchanged.
    /// See [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 }
}

/// Returns whether nonempty `area` fits embedded-graphics' signed intermediate
/// coordinate arithmetic. This checks representability, not panel intersection.
///
/// A one-pixel rectangle starting at `i32::MAX` consumes no colors.
/// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
const fn representable_rectangle(area: &Rectangle) -> bool {
    // embedded-graphics first adds size, then subtracts one for the inclusive
    // bottom-right corner. That intermediate must also fit in i32.
    // Reject invalid geometry before calling its intersection/row helpers.
    let (Ok(width), Ok(height)) = (i32::try_from(area.size.width), i32::try_from(area.size.height)) else {
        return false;
    };
    width > 0
        && height > 0
        && area.top_left.x.checked_add(width).is_some()
        && area.top_left.y.checked_add(height).is_some()
}

/// Consume exactly `count` items from `source` or stop on exhaustion.
/// Return true for a complete skip, including zero without polling the iterator.
///
/// A source starting at x = -1 consumes one hidden color before the first visible one.
/// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
#[inline]
fn skip_colors(
    source: &mut impl Iterator<Item = Rgb565>,
    count: usize,
) -> bool {
    count.checked_sub(1).is_none_or(|last| source.nth(last).is_some())
}

/// Clipped software drawing into one exclusive frame; no SPI or panel I/O.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use embedded_graphics::pixelcolor::{Rgb565, RgbColor as _};
///
/// let mut frame = FrameBuffer::new();
/// let mut target = St7789Renderer::new(&mut frame);
/// target.clear_buffer(Rgb565::BLUE);
/// let row = target.row_bytes_mut(239);
/// assert_eq!(
///     row.and_then(|line| line.last_chunk::<2>()),
///     Some(&[0x00, 0x1F]),
///     "last blue pixel"
/// );
/// ```
pub struct St7789Renderer<'frame> {
    /// Complete destination in panel byte order.
    framebuffer: &'frame mut FrameBuffer,
    /// Logical dimensions/stride; inversion is applied by panel addressing.
    geometry: Geometry,
}

impl<'frame> St7789Renderer<'frame> {
    /// Returns a landscape drawing view borrowing `framebuffer`; preserves its pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::view_config::Geometry;
    ///
    /// let mut frame = FrameBuffer::new();
    /// let target = St7789Renderer::new(&mut frame);
    /// assert_eq!(
    ///     target.geometry(),
    ///     Geometry::Landscape,
    ///     "default orientation"
    /// );
    /// ```
    #[inline]
    pub const fn new(framebuffer: &'frame mut FrameBuffer) -> Self {
        Self::with_geometry(framebuffer, Geometry::Landscape)
    }

    /// Returns a drawing view over `framebuffer` using `geometry` for bounds and
    /// row stride; does not rotate or clear existing bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::view_config::Geometry;
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut portrait = St7789Renderer::with_geometry(&mut frame, Geometry::Portrait);
    /// assert_eq!(
    ///     portrait.row_bytes_mut(319).map(|row| row.len()),
    ///     Some(480),
    ///     "portrait stride"
    /// );
    /// ```
    #[inline]
    pub const fn with_geometry(
        framebuffer: &'frame mut FrameBuffer,
        geometry: Geometry,
    ) -> Self {
        Self { framebuffer, geometry }
    }

    /// Returns the logical geometry used by all drawing and row access.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::view_config::Geometry;
    ///
    /// let mut frame = FrameBuffer::new();
    /// let portrait = St7789Renderer::with_geometry(&mut frame, Geometry::Portrait);
    /// assert_eq!(
    ///     portrait.geometry(),
    ///     Geometry::Portrait,
    ///     "retain selected axes"
    /// );
    /// ```
    #[must_use = "the geometry determines the stride and drawable bounds"]
    #[inline]
    pub const fn geometry(&self) -> Geometry { self.geometry }

    /// Returns mutable RGB565 bytes for zero-based `row`, or `None` outside the
    /// current height. Exactly twice the logical width, in panel byte order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// assert_eq!(
    ///     target.row_bytes_mut(239).map(|row| row.len()),
    ///     Some(640),
    ///     "last landscape row"
    /// );
    /// assert!(target.row_bytes_mut(240).is_none(), "past the panel");
    /// ```
    #[inline]
    pub fn row_bytes_mut(
        &mut self,
        row: usize,
    ) -> Option<&mut [u8]> {
        if row >= usize::from(self.geometry.height()) {
            return None;
        }
        let stride = usize::from(self.geometry.width()) * 2;
        self.framebuffer.get_mut(row.checked_mul(stride)?..)?.get_mut(..stride)
    }

    /// Fills every pixel with `color`, writing repeated big-endian RGB565 pairs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use embedded_graphics::pixelcolor::{Rgb565, RgbColor as _};
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// target.clear_buffer(Rgb565::GREEN);
    /// let first = target
    ///     .row_bytes_mut(0)
    ///     .and_then(|row| row.first_chunk::<2>());
    /// assert_eq!(first, Some(&[0x07, 0xE0]), "green in wire order");
    /// ```
    #[inline]
    pub fn clear_buffer(
        &mut self,
        color: Rgb565,
    ) {
        let raw: RawU16 = color.into();
        // Repeat the panel's high-byte-first pair without a host-endian word.
        let [high, low] = raw.into_inner().to_be_bytes();
        let pair_bytes = [high, low, high, low];

        for pair in self.framebuffer.as_chunks_mut::<4>().0 {
            *pair = pair_bytes;
        }
    }

    #[inline]
    /// Writes `color` at signed pixel coordinates `x`, `y`; silently ignores
    /// coordinates outside the current geometry without narrowing them first.
    ///
    /// A point at (240, 318) must not wrap into the next portrait row.
    /// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    fn set_pixel(
        &mut self,
        x: i32,
        y: i32,
        color: Rgb565,
    ) {
        let (Ok(column), Ok(row)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if let Some(line) = self.row_bytes_mut(row)
            && let Some(pixel) = line.as_chunks_mut::<2>().0.get_mut(column)
        {
            *pixel = color.into_storage().to_be_bytes();
        }
    }

    /// Return the bytes for `width` consecutive pixels from column `left` in
    /// logical `row`, or `None` for an invalid position or an overflowing span.
    ///
    /// A three-pixel fill starting at column 239 reaches only one portrait pixel.
    /// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn span(
        &mut self,
        row: i32,
        left: usize,
        width: usize,
    ) -> Option<&mut [u8]> {
        let line = self.row_bytes_mut(usize::try_from(row).ok()?)?;
        line.get_mut(left.checked_mul(2)?..)?.get_mut(..width.checked_mul(2)?)
    }
}

impl OriginDimensions for St7789Renderer<'_> {
    /// Returns logical pixel dimensions, 320x240 or 240x320.
    ///
    /// A landscape renderer reports 320 columns and 240 rows.
    /// See [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn size(&self) -> Size { Size::new(self.geometry.width().into(), self.geometry.height().into()) }
}

impl DrawTarget for St7789Renderer<'_> {
    /// Native 5/6/5-bit RGB color, serialized most significant byte first.
    type Color = Rgb565;
    /// Drawing itself cannot fail; invalid/outside rectangles are ignored.
    type Error = Infallible;

    /// Consumes all `pixels`, drawing in-bounds coordinates and clipping others.
    /// Returns success; work is proportional to the iterator, which must terminate.
    ///
    /// The portrait bottom-right corner accepts a pixel, while x = 240 is clipped.
    /// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn draw_iter<I>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            self.set_pixel(point.x, point.y, color);
        }
        Ok(())
    }

    /// Maps row-major `colors` onto `area` before clipping to panel bounds.
    /// Returns success, retaining partial writes if colors end early. Invalid or
    /// wholly off-screen rectangles consume no colors; hidden leading pixels are
    /// skipped to preserve source alignment. Huge clipped prefixes may be costly.
    ///
    /// The bottom portrait row accepts just the visible source prefix.
    /// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn fill_contiguous<I>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        if !representable_rectangle(area) {
            return Ok(());
        }
        let drawable_area = area.intersection(&self.bounding_box());
        if drawable_area.size == Size::zero() {
            return Ok(());
        }

        let (Ok(source_width), Ok(hidden_top), Ok(hidden_left), Ok(visible_width), Ok(first_x)) = (
            usize::try_from(area.size.width),
            usize::try_from(drawable_area.top_left.y.abs_diff(area.top_left.y)),
            usize::try_from(drawable_area.top_left.x.abs_diff(area.top_left.x)),
            usize::try_from(drawable_area.size.width),
            usize::try_from(drawable_area.top_left.x),
        ) else {
            return Ok(());
        };
        let Some(hidden_right) = source_width
            .checked_sub(hidden_left)
            .and_then(|remaining| remaining.checked_sub(visible_width))
        else {
            return Ok(());
        };
        let mut source = colors.into_iter();
        for _ in 0..hidden_top {
            if !skip_colors(&mut source, source_width) {
                return Ok(());
            }
        }

        let mut rows = drawable_area.rows().peekable();
        while let Some(row) = rows.next() {
            if !skip_colors(&mut source, hidden_left) {
                return Ok(());
            }
            let Some(line) = self.span(row, first_x, visible_width) else {
                return Ok(());
            };
            for pixel in line.as_chunks_mut::<2>().0 {
                let Some(color) = source.next() else { return Ok(()) };
                *pixel = color.into_storage().to_be_bytes();
            }
            if rows.peek().is_some() && !skip_colors(&mut source, hidden_right) {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Fills the visible intersection of `area` with `color`. Returns success;
    /// empty/unrepresentable rectangles are ignored and work is panel-bounded.
    ///
    /// A red fill across the right boundary leaves the preceding pixel black.
    /// See [`portrait_edges_preserve_neighbors_and_source_position`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn fill_solid(
        &mut self,
        area: &Rectangle,
        color: Self::Color,
    ) -> Result<(), Self::Error> {
        if !representable_rectangle(area) {
            return Ok(());
        }
        let drawable_area = area.intersection(&self.bounding_box());
        if drawable_area.size == Size::zero() {
            return Ok(());
        }

        let raw: RawU16 = color.into();
        let pixel_bytes @ [high, low] = raw.into_inner().to_be_bytes();
        let pair_bytes = [high, low, high, low];

        let (Ok(x_start), Ok(width)) = (
            usize::try_from(drawable_area.top_left.x),
            usize::try_from(drawable_area.size.width),
        ) else {
            return Ok(());
        };

        for y in drawable_area.rows() {
            let Some(mut row_bytes) = self.span(y, x_start, width) else {
                return Ok(());
            };

            if !x_start.is_multiple_of(2) {
                let Some((first, rest)) = row_bytes.split_first_chunk_mut::<2>() else {
                    return Ok(());
                };
                *first = pixel_bytes;
                row_bytes = rest;
            }

            let (pairs, tail) = row_bytes.as_chunks_mut::<4>();
            for pair in pairs {
                *pair = pair_bytes;
            }
            if let Some(pixel) = tail.first_chunk_mut::<2>() {
                *pixel = pixel_bytes;
            }
        }
        Ok(())
    }

    /// Fills the whole frame with `color` and returns success; no panel I/O occurs.
    ///
    /// The blue clear writes 0x001F at the first pixel.
    /// See [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn clear(
        &mut self,
        color: Self::Color,
    ) -> Result<(), Self::Error> {
        self.clear_buffer(color);
        Ok(())
    }
}

impl Debug for FrameBuffer {
    /// Report capacity without walking 153,600 bytes or exposing screen contents.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    /// A full-sized frame fits the short diagnostic used by
    /// [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("FrameBuffer")
            .field("capacity_bytes", &FRAME_BYTES)
            .finish_non_exhaustive()
    }
}

impl Debug for St7789Renderer<'_> {
    /// Expose logical geometry without borrowing or copying frame contents.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    /// A full-sized frame fits the short diagnostic used by
    /// [`default_storage_and_diagnostics_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/framebuffer.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("St7789Renderer")
            .field("geometry", &self.geometry)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    //! Exercise clipping at orientation-specific limits without device I/O.

    use super::*;

    /// Verify the default frame, panel byte order, dimensions and compact diagnostics.
    ///
    /// # Panics
    /// Fails for a changed frame layout, unexpected colors or an unbounded debug summary.
    #[test]
    fn default_storage_and_diagnostics_are_bounded() {
        let mut frame = FrameBuffer::default();
        assert_eq!(size_of::<FrameBuffer>(), 153_600);
        assert_eq!(align_of::<FrameBuffer>(), 4);
        assert!(frame.iter().all(|&byte| byte == 0), "default is black");
        let mut target = St7789Renderer::new(&mut frame);
        assert_eq!(target.size(), Size::new(320, 240));
        assert_eq!(target.clear(Rgb565::BLUE), Ok(()));
        assert!(
            heapless::format!(80; "{target:?}").is_ok_and(|text| text.contains("Landscape")),
            "renderer shows its logical axes"
        );
        assert_eq!(frame.first_chunk::<2>(), Some(&[0, 31]));
        if let Some(first) = frame.first_mut() {
            *first = 0xFF;
        }
        assert_eq!(frame.first_chunk::<2>(), Some(&[255, 31]));
        assert!(
            heapless::format!(80; "{frame:?}").is_ok_and(|text| text.contains("153600")),
            "frame summary exposes capacity only"
        );
    }

    /// Check clipping and consumed colors across the final two portrait rows.
    ///
    /// # Panics
    /// Fails if drawing crosses row bounds or reads beyond the final visible source color.
    #[test]
    fn portrait_edges_preserve_neighbors_and_source_position() {
        let mut frame = FrameBuffer::new();
        let mut target = St7789Renderer::with_geometry(&mut frame, Geometry::Portrait);
        let edge = Rectangle::new(Point::new(239, 319), Size::new(3, 2));
        assert_eq!(target.fill_solid(&edge, Rgb565::RED), Ok(()));
        assert_eq!(
            target.row_bytes_mut(319).and_then(|row| row.last_chunk::<4>()),
            Some(&[0, 0, 248, 0])
        );
        let pixels = [
            Pixel(Point::new(239, 319), Rgb565::BLUE),
            Pixel(Point::new(240, 318), Rgb565::RED),
        ];
        assert_eq!(target.draw_iter(pixels), Ok(()));
        assert_eq!(
            target.row_bytes_mut(319).and_then(|row| row.first_chunk::<2>()),
            Some(&[0, 0])
        );
        assert_eq!(
            target.row_bytes_mut(319).and_then(|row| row.last_chunk::<2>()),
            Some(&[0, 31])
        );
        let mut source = [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE].into_iter();
        let invalid = Rectangle::new(Point::new(i32::MAX, 0), Size::new(1, 1));
        assert_eq!(target.fill_contiguous(&invalid, source.by_ref()), Ok(()));
        assert_eq!(source.len(), 3);
        let left = Rectangle::new(Point::new(-1, 319), Size::new(2, 2));
        assert_eq!(target.fill_contiguous(&left, source.by_ref()), Ok(()));
        assert_eq!(source.next(), Some(Rgb565::BLUE));
        assert_eq!(
            target.row_bytes_mut(319).and_then(|row| row.first_chunk::<2>()),
            Some(&[7, 224])
        );
        assert!(target.row_bytes_mut(usize::MAX).is_none(), "no wrapping row access");
    }
}
