//! Legacy landscape geometry; configured orientations resolve through shared dashboard-config geometry.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::config::layout;
//! assert_eq!(
//!     layout::COL_WIDTH.strict_mul(4),
//!     layout::SCREEN_WIDTH,
//!     "four landscape columns"
//! );
//! assert_eq!(
//!     layout::HEADER_HEIGHT.strict_add(layout::ROW_HEIGHT.strict_mul(2)),
//!     layout::SCREEN_HEIGHT,
//!     "two rows below the header"
//! );
//! ```
/// Landscape pixel width; portrait swaps to 240.
pub const SCREEN_WIDTH: u32 = 320;

/// Landscape pixel height; portrait swaps to 320.
pub const SCREEN_HEIGHT: u32 = 240;

/// Capacity of the accepted-sample trend ring, separate from sixty graph buckets.
pub const HISTORY_SIZE: usize = 50;

/// Absolute difference between recent/older trend means required for an arrow, in canonical channel units.
pub const TREND_THRESHOLD: f32 = 0.5;

/// Fixed header height in pixels, shared by both orientations.
pub const HEADER_HEIGHT: u32 = 26;

/// Legacy landscape four-column cell width in pixels.
pub const COL_WIDTH: u32 = SCREEN_WIDTH.strict_div(4);

/// Legacy landscape two-row cell height in pixels below the header.
pub const ROW_HEIGHT: u32 = SCREEN_HEIGHT.strict_sub(HEADER_HEIGHT).strict_div(2);

/// Landscape screen horizontal midpoint in pixels from the left edge.
pub const CENTER_X: i32 = SCREEN_WIDTH.strict_div(2).cast_signed();

/// Landscape screen vertical midpoint in pixels from the top edge.
pub const CENTER_Y: i32 = SCREEN_HEIGHT.strict_div(2).cast_signed();
