#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Host checks against the production firmware's hardware-independent modules.
//!
//! This crate is deliberately outside the embedded Cargo workspace.
//!
//! # Examples
//!
//! A host renderer can inspect a submitted frame. Here no transfer starts,
//! so the owner can reclaim the request after the last read of its pixels.
//!
//! ```
//! use dashboard_host_validation::AlignedFrame;
//! use dashboard_host_validation::display::pipeline::{FrameLease, FrameLifecycle};
//! use dashboard_host_validation::display::telemetry::RenderTrace;
//!
//! let mut first = AlignedFrame::boxed();
//! let mut second = AlignedFrame::boxed();
//! let [lease, _] = FrameLease::pair(&mut first.0, &mut second.0);
//! let id = lease.id();
//! let observed = FrameLifecycle::new().begin(id).map(|token| {
//!     let request = lease.submit(token, RenderTrace::instant(0));
//!     let first_byte = request.pixels().first().copied();
//!     (first_byte, request.into_lease().id())
//! });
//! assert_eq!(
//!     observed,
//!     Ok((Some(0), id)),
//!     "reclaim the original black frame"
//! );
//! ```
//!
//! Submission moves the lease. Attempting to draw through it again fails.
//!
//! ```compile_fail,E0382
//! use dashboard_host_validation::display::FrameBuffer;
//! use dashboard_host_validation::display::pipeline::{FrameLease, FrameLifecycle};
//! use dashboard_host_validation::display::telemetry::RenderTrace;
//!
//! let (mut first, mut second) = (FrameBuffer::new(), FrameBuffer::new());
//! let [mut lease, _] = FrameLease::pair(&mut first, &mut second);
//! let Ok(token) = FrameLifecycle::new().begin(lease.id()) else {
//!     return;
//! };
//! let request = lease.submit(token, RenderTrace::instant(0));
//! lease.buffer().fill(1);
//! assert_eq!(request.pixels().first(), Some(&1), "submitted pixels");
//! ```
//!
//! Moving the request also fails while a subsequent read still borrows its pixels.
//!
//! ```compile_fail,E0505
//! use dashboard_host_validation::display::FrameBuffer;
//! use dashboard_host_validation::display::pipeline::{FrameLease, FrameLifecycle};
//! use dashboard_host_validation::display::telemetry::RenderTrace;
//!
//! let (mut first, mut second) = (FrameBuffer::new(), FrameBuffer::new());
//! let [lease, _] = FrameLease::pair(&mut first, &mut second);
//! let Ok(token) = FrameLifecycle::new().begin(lease.id()) else {
//!     return;
//! };
//! let request = lease.submit(token, RenderTrace::instant(0));
//! let pixels = request.pixels();
//! let returned = request.into_lease();
//! assert_eq!(pixels.len(), returned.pixels().len(), "same buffer");
//! ```

pub use dashboard_core::*;
pub mod probe_captures;
pub use display::framebuffer as renderer;
pub use renderer::FRAME_BYTES;

/// Heap-ownable wrapper around the production aligned 153600-byte RGB565 frame.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::AlignedFrame;
///
/// let frame = AlignedFrame::boxed();
/// assert_eq!(frame.pixel(319, 239), 0, "last landscape pixel");
/// ```
#[derive(Debug)]
pub struct AlignedFrame(
    /// Raw panel-order bytes; geometry comes from the renderer using the buffer.
    pub renderer::FrameBuffer,
);

impl AlignedFrame {
    /// Returns a zeroed production framebuffer on the host heap; allocation
    /// failure follows the standard allocator's failure behavior.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_host_validation::AlignedFrame;
    ///
    /// let frame = AlignedFrame::boxed();
    /// assert_eq!(frame.pixel(0, 0), 0, "first pixel");
    /// ```
    #[inline]
    #[must_use = "retain the allocated pixels for rendering"]
    pub fn boxed() -> Box<Self> { Box::new(Self(renderer::FrameBuffer::new())) }

    /// Returns packed RGB565 at landscape pixel (`x`, `y`) using 320-pixel stride.
    ///
    /// Callers use `x < 320`, `y < 240`. As before, only the linear offset is checked,
    /// so (320, 0) aliases (0, 1). Portrait callers must use their own stride.
    ///
    /// # Panics
    ///
    /// A linear offset outside the frame, including arithmetic overflow, cannot
    /// identify a complete pixel.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_host_validation::AlignedFrame;
    /// let mut frame = AlignedFrame::boxed();
    /// if let Some(pixel) = frame.0.first_chunk_mut::<2>() {
    ///     *pixel = [0x12, 0x34];
    /// }
    /// assert_eq!(
    ///     AlignedFrame::pixel(&frame, 0, 0),
    ///     0x1234,
    ///     "panel byte order"
    /// );
    /// ```
    #[inline]
    #[must_use = "reading a pixel does not modify the framebuffer"]
    pub fn pixel(
        &self,
        x: usize,
        y: usize,
    ) -> u16 {
        let offset = y.saturating_mul(320).saturating_add(x).saturating_mul(2);
        let (_, tail) = self.0.split_at(offset);
        let (pixel, _) = tail.split_at(2);
        pixel.iter().fold(0_u16, |word, byte| (word << 8_u8) | u16::from(*byte))
    }
}
