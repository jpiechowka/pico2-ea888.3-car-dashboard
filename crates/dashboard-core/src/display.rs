//! Two-buffer rendering, exact damage admission and observed transfer telemetry.
pub mod regions;
/// Bounded dirty regions and repaint history. Retain the original import and documentation path.
#[doc(inline)]
pub use self::regions as damage;
pub mod framebuffer;
pub mod pipeline;
pub mod sync_pulses;
/// Panel TE observations and their timing limits. Retain the original import and documentation path.
#[doc(inline)]
pub use self::sync_pulses as te;
pub mod timing;
/// Completed transfer traces, timing and rates. Retain the original import and documentation path.
#[doc(inline)]
pub use self::timing as telemetry;
pub mod transfer;
pub mod window;
pub use framebuffer::{FrameBuffer, HEIGHT, St7789Renderer, WIDTH};
