//! Pure log page rendering. All storage locks end before drawing or yielding.
//!
//! The host examples own a local software frame. Firmware borrows one of
//! its two statically allocated frames and can yield between captured rows.
//! The navigation hint is drawn separately from the captured history.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::display::{FrameBuffer, St7789Renderer};
//! use dashboard_core::logging::{Level, LogStore};
//! use dashboard_core::logging_view::LogPage;
//! use embassy_sync::blocking_mutex::raw::NoopRawMutex;
//! let store = LogStore::<NoopRawMutex>::new();
//! store.push(Level::Fault, 20, format_args!("offline"));
//! let page = LogPage::capture(&store, None);
//! let mut frame = FrameBuffer::new();
//! let mut surface = St7789Renderer::new(&mut frame);
//! let painted = {
//!     page.draw_full(&mut surface);
//!     frame.as_chunks::<2>().0.contains(&[0xF8, 0x00])
//! };
//! assert!(painted, "the full page includes the protected fault");
//! ```
use core::convert::Infallible;
use core::fmt::{self, Write as _};

use dashboard_config::{ControlMap, ControlPage, Geometry};
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;
use heapless::String;

use crate::configured_scene::target_geometry;
use crate::controls::navigation_hint;
use crate::debug_view::{draw_compact_row, draw_row};
use crate::logging::{Counters, Entry, LOG_MSG_LEN, Level, LogStore, VISIBLE_LINES, Window};
use crate::ui::{BLACK, GREEN, LABEL_FONT, RED, WHITE, YELLOW};
use crate::widgets::cell_text::label;

/// Owned log-page capture for resumable row drawing without retained storage locks.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::logging::LogStore;
/// use dashboard_core::logging_view::LogPage;
/// use dashboard_core::view_config::Geometry;
/// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
/// let store = LogStore::<NoopRawMutex>::new();
/// let page = LogPage::capture(&store, None);
/// let mut frame = FrameBuffer::new();
/// let mut surface = St7789Renderer::with_geometry(&mut frame, Geometry::Portrait);
/// let painted = {
///     page.draw_full(&mut surface);
///     frame.as_chunks::<2>().0.contains(&[0xFF, 0xE0])
/// };
/// assert!(painted, "an empty portrait page still reports counters");
/// ```
pub struct LogPage {
    /// Copied history window, or `None` if its try-lock was busy during capture.
    history: Option<Window>,
    /// Independently captured latest explicit fault; no shared transaction with history.
    fault: Option<Entry>,
    /// Independently sampled loss/truncation statistics.
    counters: Counters,
    /// Whether the caller selected a fixed history anchor rather than follow-latest.
    anchored: bool,
}
impl fmt::Debug for LogPage {
    /// Report capture status to `f` without exposing log message contents.
    ///
    /// # Errors
    ///
    /// Return the sink error if the availability or anchor fields cannot be written.
    ///
    /// The diagnostic summary does not contain the message text.
    /// See [`log_page_keeps_text_inside_one_row`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging_view.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("LogPage")
            .field("history_available", &self.history.is_some())
            .field("fault_available", &self.fault.is_some())
            .field("anchored", &self.anchored)
            .finish_non_exhaustive()
    }
}
impl LogPage {
    /// Returns owned snapshots from `store` for ending sequence `anchor` (`None`
    /// follows latest). Captures history, fault and counters separately; all locks
    /// are released before return and busy history remains visibly unavailable.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::{Level, LogStore};
    /// use dashboard_core::logging_view::LogPage;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let page = LogPage::capture(&store, None);
    /// store.push(Level::Fault, 21, format_args!("offline"));
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::new(&mut frame);
    /// let painted = {
    ///     page.draw_row(&mut surface, 0);
    ///     frame.as_chunks::<2>().0.contains(&[0xFF, 0xE0])
    /// };
    /// assert!(painted, "the captured fault row is still empty and yellow");
    /// ```
    #[inline]
    pub fn capture<M>(
        store: &LogStore<M>,
        anchor: Option<u64>,
    ) -> Self
    where
        M: RawMutex,
    {
        Self {
            history: store.window(anchor),
            fault: store.fault(),
            counters: store.counters(),
            anchored: anchor.is_some(),
        }
    }

    /// Clears the whole `display` to black and draws LOGS plus LIVE/HISTORY state.
    /// Raster writes are infallible; caller must handle transport completion separately.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::LogStore;
    /// use dashboard_core::logging_view::LogPage;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let page = LogPage::capture(&store, None);
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::new(&mut frame);
    /// let painted = {
    ///     page.draw_header(&mut surface);
    ///     frame.as_chunks::<2>().0.contains(&[0x07, 0xE0])
    /// };
    /// assert!(painted, "green page title");
    /// ```
    #[inline]
    pub fn draw_header<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Ok(()) = display.clear(BLACK);
        let style = MonoTextStyle::new(LABEL_FONT, GREEN);
        let Ok(_) = Text::new("LOGS", Point::new(4, 12), style).draw(display);
        let Ok(_) = Text::new(
            if self.anchored { "HISTORY" } else { "LIVE" },
            Point::new(
                i32::try_from(display.bounding_box().size.width)
                    .unwrap_or(i32::MAX)
                    .strict_sub(60),
                12,
            ),
            style,
        )
        .draw(display);
    }

    /// Draws captured `row` into `display`: zero is the protected fault, `1..=12`
    /// are history rows, larger indices are inert. Empty/busy history is labeled
    /// in its first row; pixel writes are infallible and no storage is reread.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::{Level, LogStore};
    /// use dashboard_core::logging_view::LogPage;
    /// use dashboard_core::view_config::Geometry;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// store.push(Level::Fault, 20, format_args!("offline"));
    /// let page = LogPage::capture(&store, None);
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::with_geometry(&mut frame, Geometry::Portrait);
    /// let painted = {
    ///     page.draw_row(&mut surface, 0);
    ///     frame.as_chunks::<2>().0.contains(&[0xF8, 0x00])
    /// };
    /// assert!(painted, "red fault prefix");
    /// ```
    #[inline]
    pub fn draw_row<D>(
        &self,
        display: &mut D,
        row: usize,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if row == 0 {
            if let Some(entry) = self.fault.as_ref() {
                draw_entry(display, entry, 28);
            } else {
                let Ok(_) = Text::new(
                    "FAULT: none this boot",
                    Point::new(4, 28),
                    MonoTextStyle::new(LABEL_FONT, YELLOW),
                )
                .draw(display);
            }
            return;
        }
        if row > VISIBLE_LINES {
            return;
        }
        let index = row.strict_sub(1);
        let history = self.history.as_ref();
        if let Some(record) = history.and_then(|window| window.entries.get(index)) {
            // At most eleven preceding rows, in the same logical coordinates
            // used by both the retained framebuffer and the Studio renderer.
            let Ok(offset) = i32::try_from(index) else {
                return;
            };
            let spacing: i32 = if portrait(display) { 20 } else { 14 };
            draw_entry(display, &record.entry, 44_i32.strict_add(offset.strict_mul(spacing)));
            return;
        }
        if row == 1 {
            let status = if history.is_some() {
                "No log entries"
            } else {
                "Log history busy"
            };
            let Ok(_) = Text::new(status, Point::new(4, 44), MonoTextStyle::new(LABEL_FONT, WHITE)).draw(display);
        }
    }

    /// Draws loss/truncation/eviction counts into `display`, using `--` for unavailable
    /// history. Loss sums saturate; eviction display clamps to `u32::MAX`. Raster writes are infallible.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::LogStore;
    /// use dashboard_core::logging_view::LogPage;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let page = LogPage::capture(&store, None);
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::new(&mut frame);
    /// let painted = {
    ///     page.draw_footer(&mut surface);
    ///     frame.as_chunks::<2>().0.contains(&[0xFF, 0xE0])
    /// };
    /// assert!(painted, "yellow application loss counters");
    /// ```
    #[inline]
    pub fn draw_footer<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let mut text: String<52> = String::new();
        let lost = self.counters.contention.saturating_add(self.counters.exhausted);
        let cut = self.counters.truncated;
        let result = if let Some(history) = self.history.as_ref() {
            let old = history.overwritten.min(u64::from(u32::MAX));
            write!(text, "lost:{lost} cut:{cut} old:{old}")
        } else {
            write!(text, "lost:{lost} cut:{cut} old:--")
        };
        if result.is_err() {
            text = label("--");
        }
        let Ok(_) = Text::new(
            &text,
            Point::new(4, if portrait(display) { 302 } else { 226 }),
            MonoTextStyle::new(if portrait(display) { &FONT_4X6 } else { LABEL_FONT }, YELLOW),
        )
        .draw(display);
    }

    /// Clears and draws this complete captured log page into `display`.
    /// Navigation hints are a separate call so adapters can use current controls.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::{Level, LogStore};
    /// use dashboard_core::logging_view::LogPage;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// store.push(Level::Fault, 20, format_args!("offline"));
    /// let page = LogPage::capture(&store, None);
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::new(&mut frame);
    /// let painted = {
    ///     page.draw_full(&mut surface);
    ///     frame.as_chunks::<2>().0.contains(&[0xF8, 0x00])
    /// };
    /// assert!(painted, "fault prefix survives the complete draw");
    /// ```
    #[inline]
    pub fn draw_full<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        self.draw_header(display);
        for row in 0..=VISIBLE_LINES {
            self.draw_row(display, row);
        }
        self.draw_footer(display);
    }

    /// Independent of counters/fault/history; callers can yield between rows.
    /// Draws the Logs-to-Dashboard navigation route from `map` into `display`,
    /// selecting compact portrait text and using infallible pixel writes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::logging::LogStore;
    /// use dashboard_core::logging_view::LogPage;
    /// use dashboard_core::view_config::ControlMap;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let page = LogPage::capture(&store, None);
    /// let mut frame = FrameBuffer::new();
    /// let mut surface = St7789Renderer::new(&mut frame);
    /// let painted = {
    ///     page.draw_hint(&mut surface, &ControlMap::default());
    ///     frame.as_chunks::<2>().0.contains(&[0x07, 0xE0])
    /// };
    /// assert!(painted, "default route is visible");
    /// ```
    #[inline]
    pub fn draw_hint<D>(
        &self,
        display: &mut D,
        map: &ControlMap,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let hint = navigation_hint(map, ControlPage::Logs, ControlPage::Dashboard);
        if portrait(display) {
            draw_compact_row(display, 4, 288, 232, hint.as_str(), GREEN);
        } else {
            draw_row(display, 4, 212, 316, hint.as_str(), GREEN);
        }
    }
}
/// Draws `entry` into `display` at baseline `y` pixels, replacing control
/// characters with `?`.
///
/// Timestamp text wraps modulo 100000 ms; the stored timestamp
/// remains full-width. Chooses font and pixel offset by target geometry.
///
/// A newline becomes a question mark and 100023 ms displays as 00023.
/// See [`log_page_keeps_text_inside_one_row`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging_view.rs).
fn draw_entry<D>(
    display: &mut D,
    entry: &Entry,
    y: i32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let compact = portrait(display);
    let font = if compact { &FONT_4X6 } else { LABEL_FONT };
    let color = match entry.level {
        Level::Info => GREEN,
        Level::Fault => RED,
    };
    let mut prefix: String<16> = String::new();
    if write!(
        prefix,
        "[{}] {:05}",
        entry.level.prefix(),
        entry.timestamp_ms.strict_rem(100_000)
    )
    .is_err()
    {
        prefix = label("--");
    }
    let Ok(_) = Text::new(&prefix, Point::new(4, y), MonoTextStyle::new(font, color)).draw(display);
    // A log is one row. Control characters cannot move its cursor into a
    // neighbouring entry or the separately protected fault row.
    let mut message: String<LOG_MSG_LEN> = String::new();
    for character in entry.message.as_str().chars() {
        if message
            .push(if character.is_control() { '?' } else { character })
            .is_err()
        {
            break;
        }
    }
    let Ok(_) = Text::new(
        &message,
        Point::new(if compact { 52 } else { 76 }, y),
        MonoTextStyle::new(font, WHITE),
    )
    .draw(display);
}

/// Returns whether `display` has the exact shared portrait size, 240 by 320 pixels.
///
/// The twelfth line uses the portrait spacing on the 240 by 320 panel.
/// See [`complete_log_rows_fit_both_panels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging_view.rs).
fn portrait<D>(display: &D) -> bool
where
    D: Dimensions,
{
    target_geometry(display) == Geometry::Portrait
}

#[cfg(test)]
/// Infallible software-only coverage of the two panel geometries.
mod tests {
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    use super::*;
    use crate::display::{FrameBuffer, St7789Renderer};

    /// Tracks the complete requested raster, before any target clipping.
    struct Ink {
        /// Logical target extent, in pixels.
        size: Size,
        /// Attempted writes outside the panel or caller-specified row band.
        escaped: bool,
        /// Inclusive first allowed Y coordinate.
        top: i32,
        /// Exclusive upper Y bound for this row.
        end: i32,
        /// Whether a nonblack pixel was requested.
        visible: bool,
    }
    impl OriginDimensions for Ink {
        /// Returns the logical screen extent in pixels.
        fn size(&self) -> Size { self.size }
    }
    impl DrawTarget for Ink {
        /// Match the production framebuffer pixel format.
        type Color = Rgb565;
        /// Out-of-bounds attempts are recorded instead of failing early.
        type Error = Infallible;

        /// Records the coordinates of `pixels` without clipping them first.
        ///
        /// # Errors
        ///
        /// Always returns unit. Invalid coordinates remain visible as test failures.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            for Pixel(point, color) in pixels {
                self.escaped |= point.y < self.top || point.y >= self.end || !self.bounding_box().contains(point);
                self.visible |= color != BLACK;
            }
            Ok(())
        }
    }

    /// Maximum messages and counter labels fit both orientations, including the final history row.
    ///
    /// # Panics
    ///
    /// Panics if an active row is blank, escapes its band or an invalid row draws pixels.
    #[test]
    fn complete_log_rows_fit_both_panels() {
        let store = LogStore::<NoopRawMutex>::new();
        for _ in 0..VISIBLE_LINES {
            store.push(
                Level::Fault,
                u64::MAX,
                format_args!("0123456789012345678901234567890123456789"),
            );
        }
        let mut page = LogPage::capture(&store, Some(12));
        page.counters.contention = u32::MAX;
        page.counters.exhausted = u32::MAX;
        page.counters.truncated = u32::MAX;
        assert!(page.history.is_some());
        if let Some(window) = page.history.as_mut() {
            window.overwritten = u64::MAX;
        }
        let bands: [(Size, i32, i32, i32, i32); 2] = [
            (Size::new(320, 240), 32, 187, 203, 217),
            (Size::new(240, 320), 32, 257, 280, 295),
        ];
        for (size, first, last, hint, footer) in bands {
            let mut ink = Ink {
                size,
                top: 15,
                end: 32,
                escaped: false,
                visible: false,
            };
            page.draw_row(&mut ink, 0);
            assert!(ink.visible && !ink.escaped, "protected fault");
            ink.top = first;
            ink.end = 52_i32;
            ink.visible = false;
            page.draw_row(&mut ink, 1);
            assert!(ink.visible && !ink.escaped, "first history row");
            ink.top = last;
            ink.end = hint;
            ink.visible = false;
            page.draw_row(&mut ink, VISIBLE_LINES);
            assert!(ink.visible && !ink.escaped, "last history row");
            ink.top = footer;
            ink.end = i32::try_from(size.height).unwrap_or(i32::MAX);
            ink.visible = false;
            page.draw_footer(&mut ink);
            assert!(ink.visible && !ink.escaped, "maximum counter values");
            ink.visible = false;
            page.draw_row(&mut ink, usize::MAX);
            assert!(!ink.visible && !ink.escaped, "invalid row is inert");
        }
    }

    /// Wrapped timestamps and sanitized control characters produce identical pixels.
    ///
    /// # Panics
    ///
    /// Panics on differing rasters or if the debug summary discloses a message.
    #[test]
    fn log_page_keeps_text_inside_one_row() {
        let store = LogStore::<NoopRawMutex>::new();
        store.push(Level::Info, 100_023, format_args!("line\nbreak"));
        let page = LogPage::capture(&store, None);
        let mut summary = String::<160>::new();
        assert_eq!(write!(&mut summary, "{page:?}"), Ok(()));
        assert!(!summary.contains("break"));
        let expected = Entry::new(Level::Info, 23, format_args!("line?break"));
        let mut frame = FrameBuffer::new();
        let mut reference = FrameBuffer::new();
        for geometry in Geometry::ALL {
            frame.fill(0);
            reference.fill(0);
            page.draw_row(&mut St7789Renderer::with_geometry(&mut frame, geometry), 1);
            draw_entry(
                &mut St7789Renderer::with_geometry(&mut reference, geometry),
                &expected,
                44,
            );
            assert_eq!(frame, reference, "display-only normalization");
        }
    }
}
