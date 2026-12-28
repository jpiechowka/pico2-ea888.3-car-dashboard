//! Ten bounded procedural scenes. Every position is selected directly from time.
//!
//! The reference grid is 320 by 240. Signed 16-bit pixel coordinates cover all
//! artwork and motion, including negative deltas. Drawing widens to 32 bits for
//! the native target and the star polygon interpolation. No off-screen clamping
//! precedes projection, and signed division rounds toward zero.
use core::fmt::Write as _;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_6X10, FONT_10X20};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle, Triangle};
use embedded_graphics::text::{Alignment, Text};

use super::{Phase, StartupProfile, StartupStatus, StartupTheme};
use crate::display::St7789Renderer;
use crate::vehicle_status::VehicleStatus;

/// Dark blue-black RGB565 outline/background ink.
const INK: Rgb565 = Rgb565::new(1, 3, 5);
/// Warm off-white RGB565 status text.
const WHITE: Rgb565 = Rgb565::new(29, 60, 28);
/// Gold RGB565 highlights and decorative indicators.
const GOLD: Rgb565 = Rgb565::new(31, 43, 5);
/// Cyan RGB565 status accent and illustrated droplets.
const CYAN: Rgb565 = Rgb565::new(3, 53, 28);
/// Blue RGB565 character fill.
const BLUE: Rgb565 = Rgb565::new(3, 19, 31);
/// Red RGB565 artwork accent, unrelated to live warning evaluation.
const RED: Rgb565 = Rgb565::new(29, 7, 5);

#[derive(Clone, Copy)]
/// Caller-owned initialization facts displayed without initiating acquisition or I/O.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::startup::StartupFacts;
/// use dashboard_core::vehicle_status::VehicleStatus;
///
/// let facts = StartupFacts {
///     vehicle: VehicleStatus::Demo,
///     config_ok: true,
///     settings_loaded: false,
///     configured_sources: 8,
/// };
/// assert_eq!(facts.configured_sources, 8, "selected sources");
/// assert_eq!(facts.vehicle, VehicleStatus::Demo, "synthetic input");
/// ```
#[derive(Debug)]
pub struct StartupFacts {
    /// Already classified acquisition/adapter state; demo is explicitly labeled synthetic.
    pub vehicle: VehicleStatus,
    /// Configuration admission succeeded rather than requiring fallback.
    pub config_ok: bool,
    /// Persistent preferences were loaded instead of defaults.
    pub settings_loaded: bool,
    /// Configured source count; displayed as selection evidence, never ECU qualification.
    pub configured_sources: u8,
}
/// Fills `target` with color `color` at landscape-reference (`x`, `y`) and size (`width`, `height`) pixels.
///
/// Portrait scales dimensions/coordinates by 3/4 and adds a 60-pixel vertical offset;
/// height has a one-pixel minimum there. Inputs are bounded scene literals; target clips edges.
///
/// The status divider at (36, 64) spans 248 by 2 landscape pixels.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn rect(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
    width: u32,
    height: u32,
    color: Rgb565,
) {
    let Ok(()) = Rectangle::new(
        Point::new(px(target, x), py(target, y)),
        Size::new(
            if portrait(target) {
                width.strict_mul(3).strict_div(4)
            } else {
                width
            },
            if portrait(target) {
                (height.strict_mul(3).strict_div(4)).max(1)
            } else {
                height
            },
        ),
    )
    .into_styled(PrimitiveStyle::with_fill(color))
    .draw(target);
}
/// Draws color `color` from reference endpoints `first` to `second` into `target`; `width` is an
/// unscaled target-pixel stroke. Endpoints follow portrait coordinate mapping.
///
/// The turbo support runs from (123, 189) to (193, 189) with a four-pixel stroke.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn line(
    target: &mut St7789Renderer<'_>,
    first: (i16, i16),
    second: (i16, i16),
    width: u32,
    color: Rgb565,
) {
    let Ok(()) = Line::new(
        Point::new(px(target, first.0), py(target, first.1)),
        Point::new(px(target, second.0), py(target, second.1)),
    )
    .into_styled(PrimitiveStyle::with_stroke(color, width))
    .draw(target);
}
/// Fills a circle of `diameter` reference pixels at top-left (`x`, `y`) in color `color`
/// into `target`. Portrait scales its center and diameter together to keep concentric rings aligned.
///
/// The 114-pixel outer turbo ring and 70-pixel inner disk share center (160, 123).
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn disk(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
    diameter: u8,
    color: Rgb565,
) {
    // Map the object center and diameter together. Independent top-left and
    // diameter rounding would move concentric rings away from their hub.
    let (position, size) = if portrait(target) {
        let scaled = u16::from(diameter).strict_mul(3).strict_div(4).max(1);
        let radius = i16::from(diameter.strict_div(2));
        let offset = i32::from(scaled.strict_div(2));
        (
            Point::new(
                px(target, x.strict_add(radius)).strict_sub(offset),
                py(target, y.strict_add(radius)).strict_sub(offset),
            ),
            scaled,
        )
    } else {
        (Point::new(i32::from(x), i32::from(y)), u16::from(diameter))
    };
    let Ok(()) = Circle::new(position, u32::from(size))
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(target);
}
/// Fills the reference-coordinate triangle `first`, `second`, `third` in `color` into `target`,
/// applying the shared portrait coordinate mapping and framebuffer clipping.
///
/// At 0 ms the first turbo blade joins (160, 123), (160, 93) and (174, 118).
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn tri(
    target: &mut St7789Renderer<'_>,
    first: (i16, i16),
    second: (i16, i16),
    third: (i16, i16),
    color: Rgb565,
) {
    let Ok(()) = Triangle::new(
        Point::new(px(target, first.0), py(target, first.1)),
        Point::new(px(target, second.0), py(target, second.1)),
        Point::new(px(target, third.0), py(target, third.1)),
    )
    .into_styled(PrimitiveStyle::with_fill(color))
    .draw(target);
}
/// Centers `value` at reference baseline `y` in `color` on `target`; `big` selects
/// 10x20 rather than 6x10 glyphs.
///
/// Portrait maps the baseline and splits the exact
/// skip/recovery hint onto two fixed rows. Fonts are not geometrically scaled.
///
/// Portrait status places the two halves of the recovery hint at baselines 284 and 298.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn text(
    target: &mut St7789Renderer<'_>,
    value: &str,
    y: i16,
    color: Rgb565,
    big: bool,
) {
    if portrait(target) && value == "TAP TO SKIP  /  HOLD Y TO RECOVER" {
        for (label, baseline) in [("TAP TO SKIP", 284_u16), ("HOLD Y TO RECOVER", 298)] {
            let Ok(_cursor) = Text::with_alignment(
                label,
                Point::new(120, i32::from(baseline)),
                MonoTextStyle::new(&FONT_6X10, color),
                Alignment::Center,
            )
            .draw(target);
        }
        return;
    }
    let font = if big { &FONT_10X20 } else { &FONT_6X10 };
    let Ok(_cursor) = Text::with_alignment(
        value,
        Point::new(i32::from(target.geometry().width()).strict_div(2), py(target, y)),
        MonoTextStyle::new(font, color),
        Alignment::Center,
    )
    .draw(target);
}
/// Return a triangular motion offset for elapsed `time_ms` and even `period` milliseconds.
///
/// Private callers use 400, 1000 or 2000 ms periods with positive reference-pixel
/// `amplitude` up to 20. The largest numerator is 40,000. Divide after doubling
/// so both halves use the same integer truncation.
///
/// At 0 ms the 2000 ms boost dial starts at an offset of -20.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn wave(
    time_ms: u16,
    period: u16,
    amplitude: u8,
) -> i16 {
    let phase = time_ms.rem_euclid(period);
    let half = period.strict_div(2);
    let ramp = phase.min(period.strict_sub(phase));
    // With ramp <= 1000 and amplitude <= 20, doubling fits in u16.
    // The quotient is 0..=40, so its signed interpretation preserves the value.
    let rise = ramp.strict_mul(u16::from(amplitude)).strict_mul(2).strict_div(half);
    rise.cast_signed().strict_sub(i16::from(amplitude))
}

/// Clears and draws startup `phase` directly into `target` using `profile` and supplied
/// status `facts`.
///
/// `elapsed` is phase-relative milliseconds; splash loops every
/// 2000 ms or freezes at 1999 ms, while `reduced_motion` fixes its artwork at 1200 ms.
/// Dashboard only clears the buffer. Custom theme draws an unavailable label here;
/// callers use the asset decoder separately. No transfer, waiting or acquisition occurs.
///
/// # Examples
///
/// A detailed status page includes the selected source count and demo label.
/// No display transfer is required to inspect the rendered RGB565 bytes.
///
/// ```rust
/// use dashboard_config::crc32;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::startup::{Phase, StartupFacts, StartupProfile, StartupStatus, draw};
/// use dashboard_core::vehicle_status::VehicleStatus;
///
/// let mut frame = FrameBuffer::new();
/// let profile = StartupProfile {
///     status: StartupStatus::Detailed,
///     ..StartupProfile::DEFAULT
/// };
/// let facts = StartupFacts {
///     vehicle: VehicleStatus::Demo,
///     config_ok: true,
///     settings_loaded: false,
///     configured_sources: 255,
/// };
/// let checksum = {
///     draw(
///         &mut St7789Renderer::new(&mut frame),
///         Phase::Status,
///         profile,
///         0,
///         false,
///         facts,
///     );
///     crc32(frame.as_slice())
/// };
/// assert_eq!(checksum, 0x9BF5_F86A, "detailed landscape status");
/// ```
#[inline]
pub fn draw(
    target: &mut St7789Renderer<'_>,
    phase: Phase,
    profile: StartupProfile,
    elapsed: u64,
    reduced_motion: bool,
    facts: StartupFacts,
) {
    target.clear_buffer(if phase == Phase::Splash { Rgb565::WHITE } else { INK });
    if phase == Phase::Status {
        text(target, "SYSTEM CHECK", 46, GOLD, true);
        rect(target, 36, 64, 248, 2, GOLD);
        text(
            target,
            if facts.config_ok {
                "CONFIGURATION LOADED"
            } else {
                "CONFIGURATION FALLBACK"
            },
            93,
            WHITE,
            false,
        );
        text(
            target,
            if facts.vehicle == VehicleStatus::Demo {
                "OBD: DEMO / SYNTHETIC"
            } else {
                facts.vehicle.label()
            },
            124,
            CYAN,
            true,
        );
        if profile.status == StartupStatus::Detailed {
            text(
                target,
                if facts.settings_loaded {
                    "SAVED PREFERENCES LOADED"
                } else {
                    "DEFAULT PREFERENCES"
                },
                154,
                WHITE,
                false,
            );
            let mut label = heapless::String::<32>::new();
            let sources = if write!(label, "{} SOURCES CONFIGURED", facts.configured_sources).is_ok() {
                label.as_str()
            } else {
                "SOURCE COUNT UNAVAILABLE"
            };
            text(target, sources, 177, WHITE, false);
            text(target, "SOURCE SELECTION IS NOT ECU PROOF", 199, CYAN, false);
        }
        text(target, "TAP TO SKIP  /  HOLD Y TO RECOVER", 225, WHITE, false);
        return;
    }
    if phase != Phase::Splash {
        return;
    }
    // Both branches bound the selected time to a single cycle.
    let selected = if reduced_motion {
        1200
    } else if profile.loop_animation {
        elapsed.rem_euclid(2000)
    } else {
        elapsed.min(1999)
    };
    // The branch above limits every possible input, including u64::MAX, to 0..=1999 ms.
    let Ok(time_ms) = u16::try_from(selected) else { return };
    match profile.theme {
        StartupTheme::Custom => text(target, "CUSTOM ARTWORK UNAVAILABLE", 120, INK, false),
        StartupTheme::Aezakmi => aezakmi(target, time_ms),
        StartupTheme::Turbo => turbo(target, time_ms),
        StartupTheme::Sanic => sanic(target, time_ms),
        StartupTheme::BoostBro => boost(target, time_ms),
        StartupTheme::WhereLambo => lambo(target, time_ms),
        StartupTheme::MachineSpirit => machine_spirit(target, time_ms),
        StartupTheme::RitualDiagnostics => ritual_diagnostics(target, time_ms),
        StartupTheme::RedGoesFasta => red_goes_fasta(target, time_ms),
        StartupTheme::BoostPadawan => boost_padawan(target, time_ms),
        StartupTheme::TurboBrainlet => turbo_brainlet(target, time_ms),
    }
    text(target, "TAP TO SKIP  /  HOLD Y TO RECOVER", 231, INK, false);
}

/// Returns whether `target` uses the 240x320 logical portrait framebuffer geometry.
///
/// The 240 by 320 status view selects a two-line hint, unlike the landscape view.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn portrait(target: &St7789Renderer<'_>) -> bool { target.geometry() == dashboard_config::Geometry::Portrait }
/// Returns bounded reference coordinate `x` mapped into `target`: portrait uses integer `3*x/4`.
///
/// The status divider starts at reference x = 36, or column 27 in portrait.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn px(
    target: &St7789Renderer<'_>,
    x: i16,
) -> i32 {
    if portrait(target) {
        i32::from(x).strict_mul(3).strict_div(4)
    } else {
        i32::from(x)
    }
}
/// Returns bounded reference coordinate `y` mapped into `target`: portrait uses integer `3*y/4 + 60`.
///
/// The status divider starts at reference y = 64, or row 108 in portrait.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn py(
    target: &St7789Renderer<'_>,
    y: i16,
) -> i32 {
    if portrait(target) {
        i32::from(y).strict_mul(3).strict_div(4).strict_add(60)
    } else {
        i32::from(y)
    }
}

/// Full-white artwork background/occlusion color.
const PAPER: Rgb565 = Rgb565::WHITE;
/// Pale gray-green RGB565 metal highlights and smoke.
const MIST: Rgb565 = Rgb565::new(27, 56, 28);
/// Midtone RGB565 metal surfaces and text.
const STEEL: Rgb565 = Rgb565::new(16, 35, 19);
/// Brown RGB565 worn panels and accent strokes.
const RUST: Rgb565 = Rgb565::new(22, 19, 8);

// Sparse vector strokes keep headlines crisp at both native geometries without
// storing raster artwork or allocating an intermediate surface.
/// Centers sparse vector glyphs from ASCII `value` in `color` into `target`, with
/// bounded reference `top`/`height` pixels.
///
/// Unknown bytes advance as blank glyphs. Scene literals are at most ten bytes long and
/// at most 46 pixels high. Even a full row of ten advances fits the signed coordinate range.
///
/// The turbo scene centers SUTUTU at reference top 27 with height 29.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn headline(
    target: &mut St7789Renderer<'_>,
    value: &str,
    top: i16,
    height: i16,
    color: Rgb565,
) {
    let advance = height.strict_mul(3).strict_div(4);
    let total = value
        .bytes()
        .fold(0_i16, |width, _| width.strict_add(advance))
        .strict_sub(height.strict_div(5));
    let mut origin = 320_i16.strict_sub(total).strict_div(2);
    let thickness = u32::from(height.strict_div(8).max(2).unsigned_abs());
    for glyph in value.bytes() {
        let project = |x: i16, y: i16| {
            (
                origin.strict_add(x.strict_mul(height).strict_div(10)),
                top.strict_add(y.strict_mul(height).strict_div(10)),
            )
        };
        for &(ax, ay, bx, by) in strokes(glyph) {
            line(target, project(ax, ay), project(bx, by), thickness, color);
        }
        origin = origin.strict_add(advance);
    }
}

/// Outline and crossbar of the letter B in tenths of the headline height.
const LETTER_B: [(i16, i16, i16, i16); 9] = [
    (0, 0, 0, 10),
    (0, 0, 4, 0),
    (4, 0, 6, 2),
    (6, 2, 4, 5),
    (0, 5, 4, 5),
    (4, 5, 6, 7),
    (6, 7, 6, 8),
    (6, 8, 4, 10),
    (0, 10, 4, 10),
];
/// Return line endpoints in tenths of the headline height for ASCII `glyph`.
/// Zero and uppercase O share the same outline. Spaces and unknown glyphs draw nothing.
///
/// The ERROR 404 headline uses the O outline for its zero.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
const fn strokes(glyph: u8) -> &'static [(i16, i16, i16, i16)] {
    match glyph {
        b'A' => &[(0, 10, 3, 0), (3, 0, 6, 10), (1, 6, 5, 6)],
        b'B' => &LETTER_B,
        b'C' => &[(6, 0, 1, 0), (1, 0, 0, 2), (0, 2, 0, 8), (0, 8, 1, 10), (1, 10, 6, 10)],
        b'D' => {
            &[
                (0, 0, 0, 10),
                (0, 0, 4, 0),
                (4, 0, 6, 2),
                (6, 2, 6, 8),
                (6, 8, 4, 10),
                (4, 10, 0, 10),
            ]
        }
        b'F' => &[(0, 0, 0, 10), (0, 0, 6, 0), (0, 5, 5, 5)],
        b'N' => &[(0, 10, 0, 0), (0, 0, 6, 10), (6, 10, 6, 0)],
        b'P' => {
            &[
                (0, 10, 0, 0),
                (0, 0, 4, 0),
                (4, 0, 6, 2),
                (6, 2, 6, 4),
                (6, 4, 4, 5),
                (4, 5, 0, 5),
            ]
        }
        b'4' => &[(5, 0, 0, 7), (0, 7, 6, 7), (5, 0, 5, 10)],
        b'E' => &[(0, 0, 0, 10), (0, 0, 6, 0), (0, 5, 5, 5), (0, 10, 6, 10)],
        b'G' => {
            &[
                (6, 1, 4, 0),
                (4, 0, 1, 0),
                (1, 0, 0, 2),
                (0, 2, 0, 8),
                (0, 8, 2, 10),
                (2, 10, 6, 10),
                (6, 10, 6, 5),
                (6, 5, 3, 5),
            ]
        }
        b'H' => &[(0, 0, 0, 10), (6, 0, 6, 10), (0, 5, 6, 5)],
        b'I' => &[(1, 0, 5, 0), (3, 0, 3, 10), (1, 10, 5, 10)],
        b'K' => &[(0, 0, 0, 10), (6, 0, 0, 6), (2, 4, 6, 10)],
        b'L' => &[(0, 0, 0, 10), (0, 10, 6, 10)],
        b'M' => &[(0, 10, 0, 0), (0, 0, 3, 5), (3, 5, 6, 0), (6, 0, 6, 10)],
        b'O' | b'0' => {
            &[
                (1, 0, 5, 0),
                (5, 0, 6, 2),
                (6, 2, 6, 8),
                (6, 8, 5, 10),
                (5, 10, 1, 10),
                (1, 10, 0, 8),
                (0, 8, 0, 2),
                (0, 2, 1, 0),
            ]
        }
        b'R' => {
            &[
                (0, 10, 0, 0),
                (0, 0, 4, 0),
                (4, 0, 6, 2),
                (6, 2, 6, 4),
                (6, 4, 4, 5),
                (4, 5, 0, 5),
                (3, 5, 6, 10),
            ]
        }
        b'S' => {
            &[
                (6, 0, 1, 0),
                (1, 0, 0, 2),
                (0, 2, 0, 4),
                (0, 4, 5, 6),
                (5, 6, 6, 7),
                (6, 7, 6, 9),
                (6, 9, 5, 10),
                (5, 10, 0, 10),
            ]
        }
        b'T' => &[(0, 0, 6, 0), (3, 0, 3, 10)],
        b'U' => &[(0, 0, 0, 8), (0, 8, 2, 10), (2, 10, 4, 10), (4, 10, 6, 8), (6, 8, 6, 0)],
        b'W' => &[(0, 0, 1, 10), (1, 10, 3, 5), (3, 5, 5, 10), (5, 10, 6, 0)],
        b'Z' => &[(0, 0, 6, 0), (6, 0, 0, 10), (0, 10, 6, 10)],
        b'?' => {
            &[
                (0, 1, 2, 0),
                (2, 0, 5, 0),
                (5, 0, 6, 2),
                (6, 2, 3, 5),
                (3, 5, 3, 6),
                (3, 9, 3, 10),
            ]
        }
        _ => &[],
    }
}

/// Scan-fills a concave five-point star in `color` on `target`, centered at reference
/// (`x`, `y`) with positive bounded `radius` pixels.
///
/// Each row uses at most ten crossings, with no intermediate image or heap allocation.
///
/// At 350 ms a gold radius-18 center fills the second dark star at (106, 165).
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn star(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
    radius: i16,
    color: Rgb565,
) {
    /// Alternating outer/inner star vertices in hundredths of the requested radius.
    const POINTS: [(i16, i16); 10] = [
        (0, -100),
        (22, -31),
        (95, -31),
        (36, 12),
        (59, 81),
        (0, 38),
        (-59, 81),
        (-36, 12),
        (-95, -31),
        (-22, -31),
    ];
    // Scan-convert the concave outline once per row instead of drawing ten
    // overlapping triangles. At most ten intersections and one row are live.
    let scale = |delta: i16| delta.strict_mul(radius).strict_div(100);
    let vertices = POINTS.map(|(dx, dy)| (px(target, x.strict_add(scale(dx))), py(target, y.strict_add(scale(dy)))));
    let top = vertices.iter().map(|point| point.1).min().unwrap_or_default();
    let bottom = vertices.iter().map(|point| point.1).max().unwrap_or_default();
    let edges = vertices.iter().zip(vertices.iter().cycle().skip(1));
    for row in top..=bottom {
        let mut crossings = [0_i32; POINTS.len()];
        let mut count = 0_usize;
        let intersections = edges
            .clone()
            .filter(|&(&(_, ay), &(_, by))| (ay <= row && by > row) || (by <= row && ay > row))
            .map(|(&(ax, ay), &(bx, by))| {
                // Crossing the row guarantees the signed vertical extent is nonzero.
                let distance = row.strict_sub(ay).strict_mul(bx.strict_sub(ax));
                ax.strict_add(distance.strict_div(by.strict_sub(ay)))
            });
        for (slot, crossing) in crossings.iter_mut().zip(intersections) {
            *slot = crossing;
            count = count.strict_add(1);
        }
        // Each stored intersection consumed exactly one available slot.
        let (filled, _) = crossings.split_at_mut(count);
        filled.sort_unstable();
        for &[left, right] in filled.as_chunks::<2>().0 {
            let width = right.abs_diff(left).strict_add(1);
            let Ok(()) = Rectangle::new(Point::new(left, row), Size::new(width, 1))
                .into_styled(PrimitiveStyle::with_fill(color))
                .draw(target);
        }
    }
}
/// Draws the cheat-code headline and progressively filled five stars into `target`
/// at bounded cycle time `time_ms` in `0..2000` milliseconds.
///
/// The second star changes from white at 349 ms to gold at 350 ms.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn aezakmi(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    text(target, "WANTED LEVEL: ZERO", 40, STEEL, false);
    headline(target, "AEZAKMI", 66, 46, INK);
    // The red/black stripe and five wanted stars preserve the original welcome identity.
    rect(target, 31, 129, 258, 4, INK);
    rect(target, 31, 122, 189, 4, RED);
    rect(target, 224, 122, 65, 4, MIST);
    for (threshold, x) in [(0, 52), (350, 106), (700, 160), (1050, 214), (1400, 268)] {
        star(target, x, 165, 22, INK);
        star(target, x, 165, 18, if time_ms >= threshold { GOLD } else { PAPER });
    }
    text(target, "CHEAT CODE ACCEPTED", 205, INK, false);
}

/// Draw `count` white blades on `target` around the reference-pixel `hub`.
///
/// Each blade takes every second point starting at `phase` in the nonempty
/// `rim`. Its inner point is half the signed offset at `lead` steps ahead.
///
/// The seven turbo blades advance one rim position between 54 and 55 ms.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn blades(
    target: &mut St7789Renderer<'_>,
    hub: (i16, i16),
    rim: &[(i16, i16)],
    phase: usize,
    lead: usize,
    count: usize,
) {
    let outer = rim.iter().cycle().skip(phase);
    let inner = outer.clone().skip(lead);
    for (&(dx, dy), &(tx, ty)) in outer.zip(inner).step_by(2).take(count) {
        tri(
            target,
            hub,
            (hub.0.strict_add(dx), hub.1.strict_add(dy)),
            (hub.0.strict_add(tx.strict_div(2)), hub.1.strict_add(ty.strict_div(2))),
            PAPER,
        );
    }
}
/// Draws the turbo volute, rotating seven-blade illustration and airflow into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds; no measured turbo state is used.
///
/// The rotor phase changes from zero to one at 55 ms while the hub stays at (160, 123).
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn turbo(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    /// Sixteen reference-pixel offsets around the illustrated compressor hub.
    const ROTOR: [(i16, i16); 16] = [
        (0, -30),
        (11, -28),
        (21, -21),
        (28, -11),
        (30, 0),
        (28, 11),
        (21, 21),
        (11, 28),
        (0, 30),
        (-11, 28),
        (-21, 21),
        (-28, 11),
        (-30, 0),
        (-28, -11),
        (-21, -21),
        (-11, -28),
    ];
    headline(target, "SUTUTU", 27, 29, INK);
    // Tangential outlet, shaded volute and concentric compressor inlet.
    rect(target, 187, 82, 62, 29, INK);
    rect(target, 192, 86, 52, 20, STEEL);
    rect(target, 232, 72, 18, 40, INK);
    rect(target, 236, 75, 10, 34, MIST);
    disk(target, 103, 66, 114, INK);
    disk(target, 106, 69, 108, STEEL);
    disk(target, 111, 74, 98, MIST);
    disk(target, 117, 80, 86, PAPER);
    disk(target, 121, 84, 78, INK);
    disk(target, 125, 88, 70, STEEL);
    let phase = usize::from(time_ms.strict_div(55)).rem_euclid(ROTOR.len());
    blades(target, (160, 123), &ROTOR, phase, 3, 7);

    disk(target, 151, 114, 18, INK);
    disk(target, 155, 118, 10, GOLD);
    let bolts: [(i16, i16); 4] = [(117, 87), (191, 97), (183, 157), (120, 153)];
    for (x, y) in bolts {
        disk(target, x.strict_sub(4), y.strict_sub(4), 8, INK);
        disk(target, x.strict_sub(2), y.strict_sub(2), 4, PAPER);
    }
    line(target, (141, 176), (128, 188), 5, INK);
    line(target, (178, 174), (188, 188), 5, INK);
    line(target, (123, 189), (193, 189), 4, INK);
    for (delay, x) in [(0, 66_i16), (180, 54), (360, 42)] {
        let offset = wave(time_ms.strict_add(delay), 1000, 3);
        let middle = (x.strict_sub(5), 126);
        line(target, (x, 111_i16.strict_sub(offset)), middle, 2, STEEL);
        line(target, middle, (x, 139_i16.strict_add(offset)), 2, STEEL);
    }
    text(target, "MORE AIR. MORE QUESTIONABLE DECISIONS.", 207, INK, false);
}
/// Draws the blue running character and bounded foot/body motion into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds.
///
/// At 0 ms the runner starts with body offset -3 and step offset -10.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn sanic(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    headline(target, "GOTTA GO", 25, 23, INK);
    text(target, "FAST", 72, BLUE, true);
    let bounce = wave(time_ms, 400, 3);
    let body_y = |baseline: i16| baseline.strict_add(bounce);
    let step = wave(time_ms, 400, 10);
    for (delay, baseline) in [(0, 107), (200, 128), (400, 149)] {
        let drift = wave(time_ms.strict_add(delay), 1000, 9);
        line(
            target,
            (drift.strict_add(45), baseline),
            (drift.strict_add(77), baseline),
            2,
            MIST,
        );
    }
    let spikes = [
        ((146, 91), (103, 87), (127, 113)),
        ((132, 108), (96, 118), (131, 132)),
        ((131, 131), (110, 151), (148, 143)),
    ];
    for ((ax, ay), (bx, by), (cx, cy)) in spikes {
        tri(target, (ax, body_y(ay)), (bx, body_y(by)), (cx, body_y(cy)), INK);
        tri(
            target,
            (ax, body_y(ay.strict_add(3))),
            (bx.strict_add(8), body_y(by.strict_add(2))),
            (cx, body_y(cy.strict_sub(3))),
            BLUE,
        );
    }
    disk(target, 125, body_y(84), 77, INK);
    disk(target, 128, body_y(87), 71, BLUE);
    tri(target, (141, body_y(93)), (147, body_y(75)), (158, body_y(93)), INK);
    tri(target, (145, body_y(92)), (148, body_y(82)), (153, body_y(92)), GOLD);
    disk(target, 144, body_y(101), 25, PAPER);
    disk(target, 166, body_y(96), 28, PAPER);
    disk(target, 154, body_y(110), 6, INK);
    disk(target, 172, body_y(104), 7, INK);
    disk(target, 151, body_y(124), 40, GOLD);
    disk(target, 184, body_y(123), 12, INK);
    line(target, (162, body_y(144)), (184, body_y(139)), 2, INK);
    line(target, (179, body_y(139)), (182, body_y(143)), 1, INK);
    disk(target, 133, body_y(150), 36, INK);
    disk(target, 136, body_y(152), 30, BLUE);
    disk(target, 144, body_y(156), 17, GOLD);
    line(target, (140, body_y(163)), (119, body_y(173)), 5, INK);
    disk(target, 110, body_y(168), 14, PAPER);
    line(target, (164, body_y(163)), (185, body_y(169)), 5, INK);
    disk(target, 182, body_y(164), 14, PAPER);
    line(target, (146, body_y(179)), (step.strict_add(136), 195), 6, BLUE);
    line(target, (158, body_y(179)), (177_i16.strict_sub(step), 195), 6, BLUE);
    for x in [step.strict_add(121), 165_i16.strict_sub(step)] {
        disk(target, x, 188, 21, INK);
        rect(target, x.strict_add(9), 190, 24, 18, INK);
        disk(target, x.strict_add(2), 190, 17, RED);
        rect(target, x.strict_add(11), 192, 19, 13, RED);
        rect(target, x.strict_add(9), 192, 6, 13, PAPER);
        line(target, (x.strict_add(2), 207), (x.strict_add(32), 207), 3, INK);
    }
}
/// Draws BOOST BRO artwork and an unnumbered decorative pressure dial into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds; the needle is not telemetry.
///
/// At 0 ms the dial offset is -20 beneath the BOOST and BRO? headlines.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn boost(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    text(target, "HOW MUCH", 37, INK, false);
    headline(target, "BOOST", 55, 45, INK);
    headline(target, "BRO?", 113, 28, RED);
    // A compact unnumbered pressure dial is artwork, never an ECU reading.
    disk(target, 129, 155, 62, INK);
    disk(target, 132, 158, 56, PAPER);
    let ticks: [(i16, i16); 5] = [(138, 176), (144, 165), (160, 162), (175, 165), (182, 176)];
    let inset = |coord: i16, center: i16| center.strict_add(coord.strict_sub(center).strict_mul(4).strict_div(5));
    for (x, y) in ticks {
        line(target, (x, y), (inset(x, 160), inset(y, 186)), 2, STEEL);
    }
    let angle = wave(time_ms, 2000, 20);
    line(
        target,
        (160, 186),
        (angle.strict_add(160), angle.abs().strict_div(2).strict_add(164)),
        3,
        RED,
    );
    disk(target, 157, 183, 6, INK);
    line(target, (36, 184), (112, 184), 2, MIST);
    line(target, (208, 184), (284, 184), 2, MIST);
}
/// Draws the worn hatchback, rotating wheels and moving road dashes into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds.
///
/// The 0 ms hatchback frame starts with vertical offset -2 and wheel offset -5.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn lambo(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    headline(target, "WHERE", 28, 27, INK);
    headline(target, "LAMBO?", 67, 34, INK);
    text(target, "BUDGET WENT INTO THE TURBO", 125, RUST, false);
    let bounce = wave(time_ms, 400, 2);
    let body_y = |baseline: i16| baseline.strict_add(bounce);
    // Hatchback silhouette: roof, sloping screen, faded panels and mismatched door.
    tri(target, (76, body_y(163)), (104, body_y(137)), (160, body_y(163)), INK);
    rect(target, 105, body_y(137), 66, 29, INK);
    tri(target, (171, body_y(137)), (210, body_y(163)), (171, body_y(163)), INK);
    rect(target, 61, body_y(161), 195, 30, INK);
    tri(target, (61, body_y(161)), (70, body_y(150)), (88, body_y(161)), INK);
    rect(target, 65, body_y(165), 187, 20, STEEL);
    tri(target, (84, body_y(161)), (107, body_y(141)), (108, body_y(161)), MIST);
    rect(target, 112, body_y(141), 24, 19, MIST);
    tri(target, (142, body_y(141)), (167, body_y(141)), (194, body_y(161)), MIST);
    rect(target, 140, body_y(165), 49, 22, RUST);
    line(target, (136, body_y(162)), (136, body_y(184)), 1, INK);
    line(target, (193, body_y(165)), (193, body_y(183)), 1, INK);
    rect(target, 145, body_y(167), 9, 2, INK);
    rect(target, 63, body_y(164), 7, 7, RED);
    rect(target, 242, body_y(164), 11, 6, GOLD);
    rect(target, 57, body_y(180), 15, 6, INK);
    rect(target, 246, body_y(179), 13, 6, INK);
    line(target, (199, body_y(173)), (211, body_y(177)), 2, INK);
    line(target, (211, body_y(177)), (220, body_y(173)), 2, INK);
    line(target, (78, body_y(155)), (67, body_y(142)), 3, INK);
    line(target, (63, body_y(141)), (82, body_y(141)), 3, RED);
    line(target, (65, body_y(188)), (49, body_y(190)), 4, RUST);
    for x in [96_i16, 220] {
        disk(target, x.strict_sub(17), 176, 34, INK);
        disk(target, x.strict_sub(11), 182, 22, MIST);
        disk(target, x.strict_sub(6), 187, 12, STEEL);
        let turn = wave(time_ms, 400, 5);
        line(
            target,
            (x.strict_sub(7), 193_i16.strict_sub(turn)),
            (x.strict_add(7), turn.strict_add(193)),
            2,
            INK,
        );
        disk(target, x.strict_sub(2), 191, 4, INK);
    }
    for offset in [0, 83, 166] {
        let x = time_ms
            .strict_div(12)
            .strict_add(offset)
            .rem_euclid(235)
            .cast_signed()
            .strict_add(34);
        line(target, (x, 214), (x.strict_add(16), 214), 1, MIST);
    }
}

/// Draw three phased wisps at reference (`x`, `y`) on `target` at cycle `time_ms` in milliseconds.
///
/// At 0 ms the burner swing is -12, placing the smoke origin at (139, 136).
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn smoke(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
    time_ms: u16,
) {
    // Three offset wisps drift upward; each is bounded independently of time history.
    for (phase, delay, shift, size) in [(0, 0, -9, 12_u8), (13, 190, 0, 15), (26, 380, 9, 18)] {
        let rise = time_ms.strict_div(35).strict_add(phase).rem_euclid(37).cast_signed();
        let drift = wave(time_ms.strict_add(delay), 1000, 5);
        let left = x.strict_add(shift).strict_add(drift);
        let top = y.strict_sub(rise);
        disk(target, left, top, size, MIST);
        disk(target, left.strict_add(4), top.strict_sub(3), size.strict_sub(1), PAPER);
    }
}
/// Draws the fixed decorative skull into `target` with reference top-left (`x`, `y`) pixels.
///
/// The diagnostic scene pins the skull at (104, 161) throughout the lamp cycle.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn skull(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
) {
    disk(target, x, y, 20, PAPER);
    rect(target, x.strict_add(5), y.strict_add(13), 10, 11, PAPER);
    disk(target, x.strict_add(3), y.strict_add(6), 6, INK);
    disk(target, x.strict_add(12), y.strict_add(6), 5, INK);
    tri(
        target,
        (x.strict_add(10), y.strict_add(11)),
        (x.strict_add(7), y.strict_add(15)),
        (x.strict_add(12), y.strict_add(15)),
        INK,
    );
    for dx in [7, 11] {
        line(
            target,
            (x.strict_add(dx), y.strict_add(19)),
            (x.strict_add(dx), y.strict_add(23)),
            1,
            INK,
        );
    }
}
/// Draws the swinging incense burner, linked chains and smoke into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds.
///
/// At 0 ms the burner swings 12 reference pixels left of center.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn machine_spirit(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    headline(target, "BLESS THIS", 24, 26, INK);
    text(target, "MACHINE SPIRIT", 72, RUST, false);
    let swing = wave(time_ms, 2000, 12);
    let cx = swing.strict_add(160);
    disk(target, cx.strict_sub(39), 121, 78, INK);
    disk(target, cx.strict_sub(35), 125, 70, GOLD);
    // Occlude the upper hemisphere to leave the bowl silhouette.
    rect(target, cx.strict_sub(41), 119, 82, 34, PAPER);
    smoke(target, swing.strict_add(151), 136, time_ms);
    // Suspension ring and three individual linked chains, with a swinging cup.
    disk(target, 154, 79, 12, INK);
    disk(target, 157, 82, 6, PAPER);
    for anchor in [124, 160, 196] {
        let end = swing.strict_add(anchor);
        for link in 0..9 {
            let x = end.strict_sub(160).strict_mul(link).strict_div(9).strict_add(160);
            let y = link.strict_mul(7).strict_add(90);
            disk(target, x.strict_sub(2), y, 5, STEEL);
            disk(target, x.strict_sub(1), y.strict_add(1), 3, PAPER);
        }
        line(target, (160, 91), (end, 153), 1, STEEL);
    }
    // The main incense plume stays visible between the suspension chains.
    let drift = wave(time_ms, 1000, 5);
    for (first, second) in [
        ((0, 146), (7, 137)),
        ((7, 137), (5, 128)),
        ((5, 128), (-4, 120)),
        ((-4, 120), (-4, 111)),
        ((-4, 111), (3, 103)),
    ] {
        line(
            target,
            (cx.strict_add(first.0).strict_add(drift), first.1),
            (cx.strict_add(second.0).strict_add(drift), second.1),
            3,
            STEEL,
        );
    }
    rect(target, cx.strict_sub(42), 151, 84, 7, INK);
    rect(target, cx.strict_sub(39), 153, 78, 3, GOLD);
    for dx in [-25, -12, 12, 25] {
        line(
            target,
            (cx.strict_add(dx), 164),
            (cx.strict_add(dx.strict_mul(3).strict_div(4)), 186),
            2,
            RUST,
        );
    }
    disk(target, cx.strict_sub(15), 161, 30, INK);
    skull(target, cx.strict_sub(10), 164);
    rect(target, cx.strict_sub(16), 195, 32, 4, INK);
    rect(target, cx.strict_sub(10), 199, 20, 4, GOLD);
    text(target, "HAVE YOU TRIED MORE INCENSE?", 215, INK, false);
}
/// Draws left-aligned 6x10 `value` text in `color` into `target` at reference baseline (`x`, `y`) pixels.
///
/// The diagnostic terminal draws NO START at (185, 120) in white.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn label_at(
    target: &mut St7789Renderer<'_>,
    value: &str,
    x: i16,
    y: i16,
    color: Rgb565,
) {
    let Ok(_cursor) = Text::new(
        value,
        Point::new(px(target, x), py(target, y)),
        MonoTextStyle::new(&FONT_6X10, color),
    )
    .draw(target);
}
/// Draws the illustrated priest, fictional terminal and blinking artwork lamps into
/// `target` at cycle time `time_ms` in `0..2000` milliseconds; text is unrelated to runtime diagnostics.
///
/// At 0 ms the ERROR 404 panel places PRAY? Y/N on baseline 140.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn ritual_diagnostics(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    headline(target, "ERROR 404", 24, 25, INK);
    text(target, "APPLY INCENSE", 70, RED, true);
    // A robed machine priest, optical implant and corrugated breather hose.
    tri(target, (116, 91), (69, 192), (157, 192), INK);
    tri(target, (116, 96), (76, 188), (152, 188), RED);
    disk(target, 88, 89, 55, INK);
    disk(target, 92, 92, 47, RED);
    tri(target, (116, 97), (99, 124), (134, 124), INK);
    disk(target, 101, 113, 29, INK);
    disk(target, 105, 117, 21, MIST);
    disk(target, 107, 121, 7, RED);
    disk(target, 119, 122, 5, INK);
    rect(target, 109, 133, 15, 7, INK);
    line(target, (121, 136), (137, 157), 5, STEEL);
    for (x, y) in [(124_i16, 140_i16), (127, 144), (130, 148), (133, 152), (136, 156)] {
        line(target, (x, y), (x.strict_add(5), y.strict_sub(3)), 1, INK);
    }
    for dx in [-15_i16, 0, 16] {
        line(
            target,
            (dx.strict_div(2).strict_add(115), 151),
            (dx.strict_add(113), 186),
            2,
            RUST,
        );
    }
    skull(target, 104, 161);
    // Diagnostic altar: NO START / PRAY? terminal, blinking lamps and incense burner.
    rect(target, 173, 99, 94, 66, INK);
    rect(target, 177, 103, 86, 55, MIST);
    rect(target, 181, 107, 78, 46, INK);
    label_at(target, "NO START", 185, 120, PAPER);
    label_at(target, "PRAY? Y/N", 183, 140, GOLD);
    rect(target, 210, 165, 18, 10, STEEL);
    line(target, (195, 176), (246, 176), 4, INK);
    for (phase, x) in [(0, 185), (1, 197), (2, 209)] {
        disk(
            target,
            x,
            157,
            4,
            if time_ms.strict_div(250).strict_add(phase).is_multiple_of(3) {
                RED
            } else {
                STEEL
            },
        );
    }
    line(target, (141, 156), (166, 170), 5, INK);
    disk(target, 161, 165, 12, MIST);
    smoke(target, 255, 191, time_ms);
    disk(target, 247, 180, 22, INK);
    disk(target, 250, 183, 16, GOLD);
    rect(target, 244, 179, 28, 4, INK);
    text(target, "PRAISE THE OMNISSIAH", 215, INK, false);
}
/// Draws the red vehicle, driver, wheel rotation and exhaust flame into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds.
///
/// At 0 ms the car has body offset -2 and flame offset -6.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn red_goes_fasta(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    headline(target, "RED GOES", 24, 26, INK);
    headline(target, "FASTA", 66, 34, RED);
    let bounce = wave(time_ms, 400, 2);
    let body_y = |baseline: i16| baseline.strict_add(bounce);
    // Exposed engine, riveted red panels, huge tyres and a very confident driver.
    tri(target, (62, body_y(156)), (89, body_y(141)), (234, body_y(156)), INK);
    rect(target, 61, body_y(156), 191, 27, INK);
    rect(target, 65, body_y(159), 183, 19, RED);
    tri(target, (88, body_y(145)), (128, body_y(145)), (144, body_y(159)), RED);
    rect(target, 172, body_y(141), 41, 17, INK);
    rect(target, 176, body_y(144), 33, 11, STEEL);
    for x in [179_i16, 189, 199] {
        rect(target, x, body_y(132), 6, 12, INK);
        rect(target, x.strict_add(2), body_y(133), 2, 8, MIST);
    }
    line(target, (62, body_y(157)), (46, body_y(132)), 5, INK);
    line(target, (40, body_y(131)), (69, body_y(131)), 5, RED);
    for x in [72, 93, 155, 230, 242] {
        disk(target, x, body_y(163), 3, PAPER);
    }
    // Ork face: asymmetric brow, tusks and a broad jaw above the roll cage.
    disk(target, 118, body_y(110), 33, INK);
    disk(target, 121, body_y(113), 27, Rgb565::new(12, 38, 5));
    rect(target, 120, body_y(129), 30, 14, INK);
    rect(target, 123, body_y(129), 24, 10, Rgb565::new(12, 38, 5));
    line(target, (124, body_y(121)), (132, body_y(123)), 3, INK);
    line(target, (137, body_y(123)), (145, body_y(119)), 3, INK);
    disk(target, 128, body_y(123), 3, RED);
    disk(target, 139, body_y(122), 3, RED);
    tri(
        target,
        (127, body_y(139)),
        (125, body_y(129)),
        (133, body_y(139)),
        PAPER,
    );
    tri(
        target,
        (138, body_y(139)),
        (145, body_y(128)),
        (144, body_y(139)),
        PAPER,
    );
    line(target, (149, body_y(141)), (163, body_y(150)), 5, INK);
    line(target, (154, body_y(148)), (165, body_y(139)), 3, STEEL);
    for x in [94_i16, 225] {
        disk(target, x.strict_sub(20), 168, 40, INK);
        disk(target, x.strict_sub(12), 176, 24, STEEL);
        disk(target, x.strict_sub(7), 181, 14, INK);
        let turn = wave(time_ms, 400, 5);
        line(
            target,
            (x.strict_sub(8), 188_i16.strict_sub(turn)),
            (x.strict_add(8), turn.strict_add(188)),
            3,
            PAPER,
        );
    }
    let flame = wave(time_ms, 400, 6);
    tri(
        target,
        (60, body_y(175)),
        (25_i16.strict_sub(flame), body_y(162)),
        (42, body_y(177)),
        RED,
    );
    tri(
        target,
        (60, body_y(175)),
        (31_i16.strict_sub(flame), body_y(173)),
        (48, body_y(183)),
        GOLD,
    );
    text(target, "MORE DAKKA. LESS TRACTION.", 215, INK, false);
}

/// Draws the robed character and levitating compressor artwork into `target`
/// at cycle time `time_ms` in `0..2000` milliseconds.
///
/// The MORE BOOST headline sits at top 25 while the 0 ms compressor offset is -6.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn boost_padawan(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    /// RGB565 green character skin and decorative motion marks.
    const SAGE: Rgb565 = Rgb565::new(15, 39, 10);
    /// RGB565 pale robe fabric.
    const ROBE: Rgb565 = Rgb565::new(27, 49, 20);
    headline(target, "MORE BOOST", 25, 26, INK);
    text(target, "YOU NEED, YOUNG PADAWAN.", 72, INK, false);
    // Long ears, wrinkled brow and a mechanic's robe frame the hovering turbo.
    tri(target, (89, 139), (63, 195), (141, 195), INK);
    tri(target, (92, 141), (69, 191), (135, 191), ROBE);
    tri(target, (92, 145), (112, 145), (104, 190), RUST);
    line(target, (91, 146), (102, 170), 3, PAPER);
    line(target, (117, 145), (105, 171), 3, PAPER);
    line(target, (78, 184), (127, 184), 3, INK);
    tri(target, (91, 112), (42, 98), (83, 133), INK);
    tri(target, (88, 115), (51, 103), (83, 128), SAGE);
    tri(target, (115, 112), (165, 98), (124, 133), INK);
    tri(target, (120, 115), (156, 103), (124, 128), SAGE);
    line(target, (56, 106), (78, 117), 2, STEEL);
    line(target, (151, 106), (132, 117), 2, STEEL);
    disk(target, 79, 99, 51, INK);
    disk(target, 82, 102, 45, SAGE);
    line(target, (94, 106), (112, 106), 1, INK);
    line(target, (91, 110), (116, 110), 1, STEEL);
    line(target, (88, 118), (99, 115), 3, INK);
    line(target, (110, 115), (121, 118), 3, INK);
    disk(target, 91, 119, 5, PAPER);
    disk(target, 113, 119, 5, PAPER);
    disk(target, 93, 119, 3, INK);
    disk(target, 113, 119, 3, INK);
    tri(target, (105, 121), (99, 131), (109, 131), STEEL);
    line(target, (95, 137), (113, 137), 2, INK);
    line(target, (99, 141), (109, 141), 1, STEEL);
    // Reaching sleeve and three raised fingers, with the other hand on a cane.
    line(target, (122, 156), (148, 148), 10, INK);
    line(target, (124, 156), (147, 149), 6, ROBE);
    disk(target, 145, 140, 14, SAGE);
    for (first, second) in [
        ((149, 145), (147, 135)),
        ((153, 144), (155, 133)),
        ((156, 147), (163, 140)),
    ] {
        line(target, first, second, 3, SAGE);
    }
    line(target, (73, 164), (61, 170), 6, ROBE);
    line(target, (61, 165), (58, 197), 4, RUST);
    disk(target, 56, 164, 9, SAGE);
    // No telemetry: this levitating compressor is an illustrated Force gag.
    let bounce = wave(time_ms, 2000, 6);
    let body_y = |baseline: i16| baseline.strict_add(bounce);
    rect(target, 246, body_y(103), 25, 16, INK);
    rect(target, 249, body_y(107), 18, 8, STEEL);
    disk(target, 195, body_y(95), 67, INK);
    disk(target, 198, body_y(98), 61, MIST);
    disk(target, 203, body_y(103), 51, STEEL);
    disk(target, 208, body_y(108), 41, INK);
    for (first, second) in [
        ((0, -17), (10, -4)),
        ((17, 0), (4, 10)),
        ((0, 17), (-10, 4)),
        ((-17, 0), (-4, -10)),
    ] {
        tri(
            target,
            (228, body_y(128)),
            (228_i16.strict_add(first.0), body_y(128).strict_add(first.1)),
            (228_i16.strict_add(second.0), body_y(128).strict_add(second.1)),
            PAPER,
        );
    }
    disk(target, 223, body_y(123), 10, GOLD);
    for (delay, offset) in [(0, 0), (200, 5), (400, 10)] {
        let spread = wave(time_ms.strict_add(delay), 1000, 2).strict_add(offset);
        let y = 176_i16.strict_add(offset);
        line(
            target,
            (208_i16.strict_sub(spread), y),
            (spread.strict_add(247), y),
            1,
            MIST,
        );
    }
    line(target, (173, body_y(135)), (184, body_y(130)), 2, SAGE);
    line(target, (179, body_y(149)), (189, body_y(145)), 2, SAGE);
    text(target, "THE SPOOL IS STRONG WITH THIS ONE", 215, INK, false);
}

/// Draw the fixed outline and moving droplets on `target` at cycle `time_ms` in milliseconds.
///
/// At 0 ms the droplet offset starts at -2 with the face outline fixed.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn brainlet_face(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    // Deliberately uneven line art: the low concave forehead, mismatched eyes,
    // grin and drool follow the owner's supplied brainlet reference.
    for path in [
        &[
            (30, 195),
            (48, 193),
            (60, 178),
            (68, 158),
            (73, 140),
            (75, 117),
            (81, 91),
            (93, 96),
            (105, 107),
            (114, 119),
            (128, 123),
            (141, 121),
            (157, 114),
            (173, 98),
            (182, 88),
            (189, 87),
            (192, 93),
            (191, 112),
            (187, 129),
            (180, 144),
            (177, 158),
            (169, 172),
            (154, 179),
            (137, 181),
            (122, 177),
            (108, 166),
            (95, 151),
            (86, 137),
            (81, 115),
            (81, 94),
        ][..],
        &[(137, 181), (138, 190), (149, 194), (171, 194), (183, 196)][..],
        &[(85, 143), (86, 158), (82, 167)][..],
        &[(72, 177), (64, 181), (59, 189)][..],
        &[(116, 188), (121, 193), (128, 195)][..],
        &[(95, 150), (111, 161), (126, 170), (143, 175), (154, 175)][..],
    ] {
        for &[start, end] in path.array_windows::<2>() {
            line(target, start, end, 2, INK);
        }
    }
    // One eye sits low and wide, the other high by the temple.
    for path in [
        &[
            (94, 126),
            (111, 127),
            (119, 132),
            (116, 137),
            (99, 137),
            (94, 133),
            (94, 126),
        ][..],
        &[(165, 107), (180, 104), (180, 114), (165, 115), (165, 107)][..],
    ] {
        for &[start, end] in path.array_windows::<2>() {
            line(target, start, end, 2, INK);
        }
    }
    disk(target, 102, 127, 10, INK);
    disk(target, 173, 105, 9, INK);
    line(target, (103, 128), (103, 130), 1, PAPER);
    line(target, (174, 106), (174, 108), 1, PAPER);
    line(target, (145, 124), (141, 125), 2, INK);
    line(target, (141, 125), (142, 129), 2, INK);
    for (first, second) in [
        ((134, 143), (145, 145)),
        ((145, 145), (158, 142)),
        ((158, 142), (170, 135)),
    ] {
        line(target, first, second, 6, INK);
    }
    let drip = wave(time_ms, 2000, 2);
    line(target, (133, 147), (132, drip.strict_add(157)), 2, CYAN);
    line(
        target,
        (132, drip.strict_add(157)),
        (134, drip.strict_add(164)),
        2,
        CYAN,
    );
    line(target, (139, 148), (140, drip.strict_add(158)), 2, CYAN);
}
/// Draws uneven character line art, moving drool and a small spinning turbo into
/// `target` at cycle time `time_ms` in `0..2000` milliseconds.
///
/// The small compressor advances to its second blade position at 85 ms.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn turbo_brainlet(
    target: &mut St7789Renderer<'_>,
    time_ms: u16,
) {
    /// Eight reference-pixel blade endpoints around the small compressor hub.
    const DIRECTIONS: [(i16, i16); 8] = [(0, -13), (9, -9), (13, 0), (9, 9), (0, 13), (-9, 9), (-13, 0), (-9, -9)];
    headline(target, "OOGA BOOGA", 26, 30, INK);
    brainlet_face(target, time_ms);
    // "Smol snail" is the turbo itself: spinning compressor and tangential outlet.
    // Its motion is bounded by the common scene clock.
    let bounce = wave(time_ms, 400, 2);
    let body_y = |baseline: i16| baseline.strict_add(bounce);
    rect(target, 242, body_y(130), 20, 11, INK);
    rect(target, 245, body_y(133), 14, 5, STEEL);
    disk(target, 205, body_y(126), 48, INK);
    disk(target, 208, body_y(129), 42, MIST);
    disk(target, 213, body_y(134), 32, INK);
    let phase = usize::from(time_ms.strict_div(85)).rem_euclid(DIRECTIONS.len());
    blades(target, (229, body_y(150)), &DIRECTIONS, phase, 1, 4);

    disk(target, 226, body_y(147), 6, GOLD);
    for (delay, offset) in [(0, 0), (200, 10), (400, 20)] {
        let trail = wave(time_ms.strict_add(delay), 1000, 4);
        line(
            target,
            (278, body_y(139).strict_add(offset)),
            (trail.strict_add(287), body_y(136).strict_add(offset)),
            1,
            STEEL,
        );
    }
    text(target, "SMOL SNAIL GO WOOSH", 215, INK, false);
}

#[cfg(test)]
mod tests {
    //! Pixel fingerprints from the pre-migration renderer in both native geometries.
    use dashboard_config::{Geometry, crc32};

    use super::{
        Phase,
        St7789Renderer,
        StartupFacts,
        StartupProfile,
        StartupStatus,
        StartupTheme,
        VehicleStatus,
        draw,
    };
    use crate::display::FrameBuffer;

    /// Check all procedural themes, status and the unavailable custom fallback at animation boundaries.
    ///
    /// # Panics
    ///
    /// Panics if row order, motion, glyphs or shape rounding change any sampled frame.
    #[test]
    fn native_scene_fingerprints() {
        let mut frame = FrameBuffer::new();
        let facts = StartupFacts {
            vehicle: VehicleStatus::Demo,
            config_ok: true,
            settings_loaded: false,
            configured_sources: 255,
        };
        let actual = Geometry::ALL.map(|geometry| {
            let profile = StartupProfile {
                status: StartupStatus::Detailed,
                ..StartupProfile::DEFAULT
            };
            draw(
                &mut St7789Renderer::with_geometry(&mut frame, geometry),
                Phase::Status,
                profile,
                0,
                false,
                facts,
            );
            let status = crc32(frame.as_slice());
            let splash = StartupTheme::ALL.map(|theme| {
                let mut fingerprint = 0_u32;
                for elapsed in [0_u64, 54, 55, 85, 349, 350, 1200, 1999, u64::MAX] {
                    draw(
                        &mut St7789Renderer::with_geometry(&mut frame, geometry),
                        Phase::Splash,
                        StartupProfile { theme, ..profile },
                        elapsed,
                        false,
                        facts,
                    );
                    fingerprint = fingerprint.rotate_left(5) ^ crc32(frame.as_slice());
                }
                fingerprint
            });
            draw(
                &mut St7789Renderer::with_geometry(&mut frame, geometry),
                Phase::Splash,
                StartupProfile {
                    theme: StartupTheme::Custom,
                    ..profile
                },
                0,
                false,
                facts,
            );
            (status, splash, crc32(frame.as_slice()))
        });
        assert_eq!(
            actual,
            [
                (
                    0x9BF5_F86A,
                    [
                        0x483E_DEA5,
                        0x7D6E_A093,
                        0xC0E5_C6B6,
                        0x8CB1_3D07,
                        0x7B10_B715,
                        0x73B0_CCF3,
                        0x26C3_F9CB,
                        0xAFA0_1E7B,
                        0x86F1_0F99,
                        0x6831_4B88
                    ],
                    0xE111_EBD1
                ),
                (
                    0x86AC_43C4,
                    [
                        0xBC43_A4CD,
                        0x70F6_DAEF,
                        0x8891_3AF6,
                        0x24BA_2CF8,
                        0x7757_6133,
                        0xD8DB_2DAD,
                        0x31CD_558B,
                        0x35A6_EAF0,
                        0x9366_D7C4,
                        0xFBC0_503C
                    ],
                    0xFFAE_9A5C
                )
            ],
            "rendered frame checksums"
        );
    }
}
