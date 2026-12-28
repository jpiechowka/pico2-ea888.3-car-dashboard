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
//! A framebuffer cannot be reused after its lease moves into a DMA request:
//! ```compile_fail
//! use dashboard_host_validation::display::{FrameBuffer, pipeline::*};
//! let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
//! let [mut lease, _] = FrameLease::pair(&mut a, &mut b);
//! let token = FrameLifecycle::new().begin(lease.id()).unwrap();
//! let request = lease.submit(token, dashboard_host_validation::display::telemetry::RenderTrace::instant(0));
//! lease.buffer()[0] = 1;
//! ```
//!
//! Nor can a request be released while its pixels are still borrowed:
//! ```compile_fail
//! use dashboard_host_validation::display::{FrameBuffer, pipeline::*};
//! let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
//! let [lease, _] = FrameLease::pair(&mut a, &mut b);
//! let token = FrameLifecycle::new().begin(lease.id()).unwrap();
//! let request = lease.submit(token, dashboard_host_validation::display::telemetry::RenderTrace::instant(0));
//! let pixels = request.pixels();
//! let lease = request.into_lease();
//! std::hint::black_box(pixels);
//! ```

pub use dashboard_core::*;
/// Read-only host capture export, source assessment and disabled Studio handoff hints.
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
/// assert_eq!(frame.pixel(319, 239), 0);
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
    /// assert_eq!(frame.pixel(0, 0), 0);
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
    /// frame.0[0] = 0x12;
    /// frame.0[1] = 0x34;
    /// assert_eq!(frame.pixel(0, 0), 0x1234, "panel byte order");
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
