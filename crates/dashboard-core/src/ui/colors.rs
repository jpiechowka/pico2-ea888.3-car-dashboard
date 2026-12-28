//! Fixed RGB565 legacy palette and encoded-channel contrast selection.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::ui::colors;
//! use embedded_graphics::prelude::IntoStorage as _;
//! assert_eq!(
//!     colors::RED.into_storage(),
//!     0xF800,
//!     "red occupies the upper five bits"
//! );
//! assert_eq!(
//!     colors::PINK.into_storage(),
//!     0xF81F,
//!     "legacy pink is magenta"
//! );
//! ```
use embedded_graphics::pixelcolor::{Rgb565, RgbColor as _};

/// RGB565 zero: unlit black background/clear color.
pub const BLACK: Rgb565 = Rgb565::BLACK;

/// RGB565 maximum on all channels for white text.
pub const WHITE: Rgb565 = Rgb565::WHITE;

/// Full red channel, zero green/blue.
pub const RED: Rgb565 = Rgb565::RED;

/// Full green channel, zero red/blue.
pub const GREEN: Rgb565 = Rgb565::GREEN;

/// Full blue channel, zero red/green.
pub const BLUE: Rgb565 = Rgb565::BLUE;

/// Full red/green channels, zero blue.
pub const YELLOW: Rgb565 = Rgb565::YELLOW;

/// Legacy pink name for RGB565 magenta: full red/blue, zero green.
pub const PINK: Rgb565 = Rgb565::MAGENTA;

/// Legacy orange encoded channels R5=31, G6=32, B5=0.
pub const ORANGE: Rgb565 = Rgb565::new(31, 32, 0);

/// Legacy dark gray encoded channels R5=8, G6=16, B5=8.
pub const GRAY: Rgb565 = Rgb565::new(8, 16, 8);

/// Legacy dark teal encoded channels R5=0, G6=20, B5=10.
pub const DARK_TEAL: Rgb565 = Rgb565::new(0, 20, 10);

/// Legacy label/outline threshold in encoded RGB565, not the configuration
/// validator's gamma-corrected contrast ratio.
///
/// Returns black for `color`'s expanded 8-bit weighted luma>=128, otherwise white.
/// Weights 77/150/29 sum to 256; this heuristic is not a WCAG contrast guarantee.
///
/// Increasing blue from 30 to 31 at red zero and green 42 changes white text to black. See
/// [`adjacent_blue_values_cross_luma_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ui/colors.rs).
#[inline]
pub(crate) fn readable_foreground(color: Rgb565) -> Rgb565 {
    let r5 = u32::from(color.r());
    let g6 = u32::from(color.g());
    let b5 = u32::from(color.b());
    let r8 = (r5 << 3_u32) | (r5 >> 2_u32);
    let g8 = (g6 << 2_u32) | (g6 >> 4_u32);
    let b8 = (b5 << 3_u32) | (b5 >> 2_u32);
    let luma = r8
        .strict_mul(77)
        .strict_add(g8.strict_mul(150))
        .strict_add(b8.strict_mul(29))
        >> 8_u32;
    if luma >= 128 { BLACK } else { WHITE }
}

#[cfg(test)]
/// Legacy contrast uses bit replication before applying integer weights.
mod tests {
    use super::{BLACK, Rgb565, WHITE, readable_foreground};
    /// A single least-significant blue bit crosses the luma threshold.
    ///
    /// # Panics
    /// Panics if weighted luma 127 or 128 selects the wrong text color.
    #[test]
    fn adjacent_blue_values_cross_luma_boundary() {
        assert_eq!(readable_foreground(Rgb565::new(0, 42, 30)), WHITE, "below 128");
        assert_eq!(readable_foreground(Rgb565::new(0, 42, 31)), BLACK, "at 128");
    }
}
